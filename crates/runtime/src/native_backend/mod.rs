//! Host-native execution for verified numeric functions.
//!
//! The first backend slice compiles verified integer bytecode to machine code.
//! Functions that exceed the machine integer range deopt to the VM, which keeps
//! Guion's arbitrary-precision integer behavior.
//!
//! This module holds what the VM and the machine code share: value layouts, bridge codes and the
//! analyses that decide what may be compiled. The code generator itself is in `jit`, behind the
//! `jit` feature.

// Without the code generator, the analyses that feed it have no caller.
#![cfg_attr(not(feature = "jit"), allow(dead_code))]

use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use super::{NativeConstants, NativeListArena, NativeVmContinuationFrame};
use guion_model::{Artifact, Function, HigherOrderKind, Op, Type, Value};

mod collections;
pub(crate) use collections::released_operands;
#[cfg(feature = "jit")]
mod cold_exits;
#[cfg(feature = "jit")]
mod emit_rows;
#[cfg(feature = "jit")]
mod jit;
mod machine_stack;
#[cfg(all(feature = "jit", target_arch = "x86_64", any(unix, windows)))]
mod near_memory;
pub(crate) mod paths;
#[cfg(feature = "jit")]
pub use jit::live_native_modules;
#[cfg(feature = "jit")]
pub(crate) use jit::NativeBackend;

/// Without the `jit` feature there is no code generator: `compile` never produces a backend, so a
/// runtime runs every function in the VM and reports no machine code.
#[cfg(not(feature = "jit"))]
#[derive(Debug)]
pub(crate) enum NativeBackend {}

#[cfg(not(feature = "jit"))]
impl NativeBackend {
    pub(crate) fn compile(
        _artifact: &Artifact,
        _symbols: NativeSymbols,
        _profile_guest_branches: bool,
        _roots: Option<&[usize]>,
        _limits: &guion_vm_core::VmLimits,
    ) -> Option<Self> {
        None
    }

    pub(crate) fn function_count(&self) -> usize {
        match *self {}
    }

    pub(crate) fn bytecode_instruction_count(&self) -> usize {
        match *self {}
    }

    pub(crate) fn bytecode_block_count(&self) -> usize {
        match *self {}
    }

    pub(crate) fn cranelift_ir_block_count(&self) -> usize {
        match *self {}
    }

    pub(crate) fn cranelift_ir_instruction_count(&self) -> usize {
        match *self {}
    }

    pub(crate) fn compile_profile_json(&self) -> guion_json::Value {
        match *self {}
    }

    pub(crate) fn eligibility_profile_json(
        _artifact: &Artifact,
        _limits: &guion_vm_core::VmLimits,
    ) -> guion_json::Value {
        guion_json::json!({
            "functions": [],
            "rejected_functions": [],
            "finalize_nanoseconds": 0
        })
    }

    pub(crate) fn compiled_function_names(&self, _artifact: &Artifact) -> Vec<String> {
        match *self {}
    }

    pub(crate) fn shared_code(&self) -> Arc<NativeCode> {
        match *self {}
    }
}

pub(crate) const NATIVE_INLINE_LIST_ITEMS: usize = 8;
pub(crate) const NATIVE_BRIDGE_JSON_TRY_TEXT: i64 = 1;
pub(crate) const NATIVE_BRIDGE_JSON_TRY_GET: i64 = 3;
pub(crate) const NATIVE_BRIDGE_JSON_TRY_INT: i64 = 4;
pub(crate) const NATIVE_BRIDGE_JSON_PARSE: i64 = 5;
pub(crate) const NATIVE_BRIDGE_FILE_NEXT_LINE: i64 = 6;
pub(crate) const NATIVE_BRIDGE_ARGS: i64 = 7;
pub(crate) const NATIVE_BRIDGE_TEXT_EQUAL: i64 = 8;
pub(crate) const NATIVE_BRIDGE_PRINT_ERR: i64 = 9;
pub(crate) const NATIVE_BRIDGE_MAKE_TYPED_MAP: i64 = 10;
pub(crate) const NATIVE_BRIDGE_JSON_ARRAY: i64 = 11;
pub(crate) const NATIVE_BRIDGE_MAP_KEYS: i64 = 12;
pub(crate) const NATIVE_BRIDGE_JSON_INDEX: i64 = 13;
pub(crate) const NATIVE_BRIDGE_TEXT_CHARS: i64 = 17;
pub(crate) const NATIVE_BRIDGE_JSON_GET: i64 = 18;
pub(crate) const NATIVE_BRIDGE_JSON_STRINGIFY: i64 = 19;
pub(crate) const NATIVE_BRIDGE_TEXT_CONCAT: i64 = 20;
pub(crate) const NATIVE_BRIDGE_JSON_OBJECT: i64 = 21;
pub(crate) const NATIVE_BRIDGE_MAP_INDEX: i64 = 22;
pub(crate) const NATIVE_BRIDGE_MAP_SET: i64 = 23;
pub(crate) const NATIVE_BRIDGE_JSON_INT: i64 = 24;
pub(crate) const NATIVE_BRIDGE_MAP_HAS: i64 = 25;
pub(crate) const NATIVE_BRIDGE_JSON_TEXT: i64 = 26;
pub(crate) const NATIVE_BRIDGE_FILE_OPEN_LINES: i64 = 27;
pub(crate) const NATIVE_BRIDGE_FILE_CLOSE: i64 = 28;
pub(crate) const NATIVE_BRIDGE_TEXT_COLLAPSE_WHITESPACE: i64 = 29;
pub(crate) const NATIVE_BRIDGE_TIME_PARSE_TIMESTAMP: i64 = 30;
pub(crate) const NATIVE_BRIDGE_TIME_FORMAT_UTC: i64 = 31;
pub(crate) const NATIVE_BRIDGE_TEXT_SLICE: i64 = 32;
pub(crate) const NATIVE_BRIDGE_JSON_SET_LOCAL: i64 = 33;
pub(crate) const NATIVE_BRIDGE_JSON_PUSH_LOCAL: i64 = 34;
pub(crate) const NATIVE_BRIDGE_TEXT_FIND: i64 = 35;
pub(crate) const NATIVE_BRIDGE_TEXT_SPLIT: i64 = 36;
pub(crate) const NATIVE_BRIDGE_TEXT_REPLACE: i64 = 37;
pub(crate) const NATIVE_BRIDGE_TEXT_TRIM: i64 = 38;
pub(crate) const NATIVE_BRIDGE_TEXT_JOIN: i64 = 39;
pub(crate) const NATIVE_BRIDGE_TEXT_LENGTH: i64 = 40;
pub(crate) const NATIVE_BRIDGE_MAKE_RECORD: i64 = 14;
pub(crate) const NATIVE_BRIDGE_GET_FIELD: i64 = 15;
pub(crate) const NATIVE_BRIDGE_ARRAY: i64 = 41;
pub(crate) const NATIVE_BRIDGE_LIST: i64 = 42;
pub(crate) const NATIVE_BRIDGE_NUMBER_TO_TEXT: i64 = 43;
pub(crate) const NATIVE_BRIDGE_TEXT_LOWER: i64 = 44;
pub(crate) const NATIVE_BRIDGE_TEXT_UPPER: i64 = 45;
pub(crate) const NATIVE_BRIDGE_FRAMES: i64 = 46;
pub(crate) const NATIVE_BRIDGE_SHOW: i64 = 47;
pub(crate) const NATIVE_BRIDGE_COLLECTION: i64 = 48;

pub(crate) const NATIVE_DIRECT_OPERATION_NAMES: [&str; 60] = [
    "json_parse",
    "json_try_text",
    "json_try_get",
    "json_try_int",
    "file_next_line",
    "get_field",
    "args",
    "text_equal",
    "print_err",
    "make_typed_map",
    "json_array",
    "map_keys",
    "json_index",
    "text_chars",
    "json_get",
    "json_stringify",
    "text_concat",
    "json_object",
    "map_index",
    "map_set",
    "json_int",
    "map_has",
    "json_text",
    "file_open_lines",
    "file_close",
    "text_collapse_whitespace",
    "time_parse_timestamp",
    "time_format_utc",
    "text_slice",
    "json_set_local",
    "json_push_local",
    "text_find",
    "text_split",
    "text_replace",
    "text_trim",
    "text_join",
    "text_length",
    "array_1",
    "array_2",
    "array_3",
    "list_1",
    "list_2",
    "list_3",
    "number_to_text",
    "text_lower",
    "text_upper",
    "frames_1",
    "frames_2",
    "frames_3",
    "frames_4",
    "frames_5",
    "frames_6",
    "frames_7",
    "frames_8",
    "show_1",
    "show_2",
    "collection_1",
    "collection_2",
    "collection_3",
    "frames_0",
];

pub(crate) const NATIVE_BRIDGE_TAG_INT: i64 = 1;
pub(crate) const NATIVE_BRIDGE_TAG_FLOAT: i64 = 2;
pub(crate) const NATIVE_BRIDGE_TAG_BOOL: i64 = 3;
const NATIVE_BRIDGE_TAG_HANDLE: i64 = 4;
const NATIVE_BRIDGE_TAG_NATIVE_RECORD_BASE: i64 = -1024;

pub(crate) fn native_record_bridge_tag(record_index: usize) -> Option<i64> {
    NATIVE_BRIDGE_TAG_NATIVE_RECORD_BASE.checked_sub(i64::try_from(record_index).ok()?)
}

pub(crate) fn native_record_bridge_index(tag: i64) -> Option<usize> {
    if tag > NATIVE_BRIDGE_TAG_NATIVE_RECORD_BASE {
        return None;
    }
    usize::try_from(NATIVE_BRIDGE_TAG_NATIVE_RECORD_BASE.checked_sub(tag)?).ok()
}

/// The tag of a list of machine code's own that an operation takes as the interpreter's value,
/// from the number of its type (`intern_type`).
const NATIVE_BRIDGE_TAG_LIST_BASE: i64 = 1024;

#[cfg(feature = "jit")]
pub(crate) fn native_list_bridge_tag(ty: &Type) -> i64 {
    NATIVE_BRIDGE_TAG_LIST_BASE.saturating_add(crate::intern_type(ty))
}

pub(crate) fn native_list_bridge_type(tag: i64) -> Option<i64> {
    tag.checked_sub(NATIVE_BRIDGE_TAG_LIST_BASE)
        .filter(|index| *index >= 0)
}

pub(crate) const NATIVE_TAGGED_RESULT_OK: i64 = 1;
pub(crate) const NATIVE_TAGGED_RESULT_ERR: i64 = 2;
pub(crate) const NATIVE_TAGGED_OPTION_SOME: i64 = 3;
pub(crate) const NATIVE_TAGGED_OPTION_NONE: i64 = 4;
pub(crate) const NATIVE_CONSTANT_HANDLE_BASE: i64 = 1_i64 << 60;

/// A function value that captures nothing is not an arena handle: it is this word plus the
/// function's index, so making one allocates nothing and it needs no arena to be read. Arena
/// handles, constant handles and tagged values are all below it, and a function index is far
/// below the bit it sets.
pub(crate) const NATIVE_FN_IMMEDIATE_BASE: i64 = 1_i64 << 62;

/// The word machine code holds for the function value `Value::Function(index)`.
pub(crate) fn native_fn_immediate(index: usize) -> Option<i64> {
    let index = i64::try_from(index)
        .ok()
        .filter(|index| *index < (1 << 40))?;
    Some(NATIVE_FN_IMMEDIATE_BASE | index)
}

/// The function a word made by `native_fn_immediate` names; `None` for any other word.
pub(crate) fn native_fn_immediate_index(word: i64) -> Option<usize> {
    if word & NATIVE_FN_IMMEDIATE_BASE == 0 || word < 0 {
        return None;
    }
    usize::try_from(word & !NATIVE_FN_IMMEDIATE_BASE).ok()
}

fn native_constant_handles(artifact: &Artifact) -> Vec<Vec<Option<i64>>> {
    let mut next = 0_i64;
    artifact
        .functions
        .iter()
        .map(|function| {
            function
                .code
                .iter()
                .map(|instruction| {
                    if matches!(&instruction.op, Op::Const(Value::Text(_) | Value::Bytes(_))) {
                        let handle = NATIVE_CONSTANT_HANDLE_BASE.checked_add(next)?;
                        next = next.checked_add(1)?;
                        Some(handle)
                    } else {
                        None
                    }
                })
                .collect()
        })
        .collect()
}

/// Stable, invocation-local layout for Result and Option values inside native code.
/// Handles are negative pointers into stable inline arena slots or overflow chunks;
/// ordinary arena handles remain positive indices. The VM value is materialized only
/// at a VM/native boundary.
#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct NativeTaggedValue {
    pub(crate) kind: i64,
    pub(crate) payload_tag: i64,
    pub(crate) payload: i64,
    pub(crate) clone_charge_bytes: u64,
}

/// The constants machine code reads: every value of a type it holds in a local or a parameter
/// (`NativeConstants::add` lays each out).
fn native_constant_type(ty: &Type, records: &[guion_model::RecordDefinition]) -> bool {
    match ty {
        Type::Int | Type::Float64 | Type::Bool | Type::Unit | Type::Text | Type::Bytes => true,
        Type::List(item) => native_list_kind(item).is_some() && native_constant_type(item, records),
        Type::Map(_) => true,
        Type::Option(inner) => native_constant_type(inner, records),
        Type::Result(ok, error) => {
            native_constant_type(ok, records) && native_constant_type(error, records)
        }
        Type::Record(name) => records.iter().any(|record| record.name == *name),
        _ => false,
    }
}

/// Whether every `Int` machine code holds as a word of `value` fits one.
fn constant_words_fit(value: &Value) -> bool {
    match value {
        Value::Int(value) => value.to_i64().is_some(),
        Value::List(items) => items.iter().all(constant_words_fit),
        Value::Record(_, fields) => fields.iter().all(constant_words_fit),
        Value::OptionSome(held) | Value::ResultOk(held) | Value::ResultErr(held) => {
            constant_words_fit(held)
        }
        _ => true,
    }
}

/// Whether machine code can use `constant`. An integer of 18 digits always fits a word, so only
/// a constant with a longer one is looked through.
fn native_constant(
    constant: &guion_model::Constant,
    records: &[guion_model::RecordDefinition],
) -> bool {
    native_constant_type(&constant.ty, records)
        && (constant.extent.integer_digits < NATIVE_WORD_DIGITS
            || constant_words_fit(&constant.value))
}

/// Whether the constant list the instruction at `ip` loads may be copied by an update of the
/// local it is stored to, here or (where it is returned) in a caller. A loop then makes a list
/// each time round, as it does for a list literal.
fn constant_list_may_be_copied(function: &Function, ip: usize) -> bool {
    match function.code.get(ip + 1).map(|next| &next.op) {
        Some(Op::Return) => true,
        Some(Op::Store(slot)) => {
            function.code.iter().any(|instruction| {
                collections::list_update_slot(&instruction.op) == Some(*slot)
                    || matches!(instruction.op, Op::CollectionLocal(_, updated) if updated == *slot)
            }) || function.code.windows(2).any(|pair| {
                matches!(pair[0].op, Op::Load(loaded) if loaded == *slot)
                    && matches!(pair[1].op, Op::Return)
            })
        }
        _ => false,
    }
}

/// The operand and result types of a host operation whose types the instruction alone fixes, and
/// which machine code runs through the runtime as the interpreter's own operation over decoded
/// operands: the XML and charset instructions, the JSON reads that convert what they find, and the
/// Frames functions machine code calls. Each takes at most `NATIVE_BRIDGE_MAX_ARGUMENTS`.
pub(crate) fn native_host_signature(op: &Op) -> Option<(Vec<Type>, Type)> {
    let json_read = |ok: Type| {
        Some((
            vec![Type::Json, Type::Text],
            Type::Result(Box::new(ok), Box::new(Type::JsonError)),
        ))
    };
    match op {
        Op::TextParseInt => Some((
            vec![Type::Text],
            Type::Result(Box::new(Type::Int), Box::new(Type::FileError)),
        )),
        Op::TextParseFloat => Some((
            vec![Type::Text],
            Type::Result(Box::new(Type::Float64), Box::new(Type::FileError)),
        )),
        // The integer bit operations are machine instructions, not a call to the runtime.
        Op::Codec(function) if !function.is_integer_bit_operation() => {
            Some(guion_vm_core::codec_signature(*function))
        }
        Op::BytesFromText => Some((vec![Type::Text], Type::Bytes)),
        Op::BytesJoin => Some((vec![Type::List(Box::new(Type::Bytes))], Type::Bytes)),
        Op::BytesFromInts => Some((vec![Type::List(Box::new(Type::Int))], Type::Bytes)),
        Op::Regex(function) if native_regex_function(*function) => Some((
            function.operand_types(),
            guion_vm_core::regex_result_type(*function),
        )),
        Op::Fs(function) => Some((
            vec![Type::Text; function.arity()],
            guion_vm_core::fs_result_type(*function),
        )),
        Op::FileErrorCode | Op::FileErrorMessage => Some((vec![Type::FileError], Type::Text)),
        Op::FileErrorLine | Op::FileErrorColumn => Some((vec![Type::FileError], Type::Int)),
        Op::JsonNull => Some((vec![], Type::Json)),
        Op::JsonTryGetText => json_read(Type::Text),
        Op::JsonTryGetInt => json_read(Type::Int),
        Op::Xml(function) => Some((function.operand_types(), function.result_type())),
        Op::Charset(function) => Some((function.operand_types(), function.result_type())),
        Op::Frames(function) if native_frames_function(*function) => {
            Some((function.operand_types(), function.result_type()))
        }
        _ => None,
    }
}

/// The regex operations machine code runs through the runtime: those that answer with text or a
/// `Bool` (a list inside a `Result` would have to be adopted).
pub(crate) fn native_regex_function(function: guion_model::RegexFunction) -> bool {
    use guion_model::RegexFunction as R;
    matches!(
        function,
        R::IsMatch
            | R::Replace
            | R::ReplaceFirst
            | R::Escape
            | R::Compile
            | R::Sub
            | R::ReplaceCount
    )
}

/// The result type of a host operation, without building its operands' types where the
/// operation can say it alone: this is asked once per value that comes back as a list.
pub(crate) fn native_host_result(op: &Op) -> Option<Type> {
    match op {
        Op::Xml(function) => Some(function.result_type()),
        Op::Charset(function) => Some(function.result_type()),
        _ => native_host_signature(op).map(|(_, result)| result),
    }
}

/// The number of operands of a host operation `native_host_signature` knows, without building
/// its types.
pub(crate) fn native_host_arity(op: &Op) -> Option<usize> {
    match op {
        Op::TextParseInt
        | Op::TextParseFloat
        | Op::FileErrorCode
        | Op::FileErrorMessage
        | Op::FileErrorLine
        | Op::FileErrorColumn => Some(1),
        Op::Fs(function) => Some(function.arity()),
        Op::JsonNull => Some(0),
        Op::Codec(function) if !function.is_integer_bit_operation() => Some(function.arity()),
        Op::BytesFromText | Op::BytesJoin | Op::BytesFromInts => Some(1),
        Op::Regex(function) if native_regex_function(*function) => Some(function.arity()),
        Op::JsonTryGetText | Op::JsonTryGetInt | Op::MapGetOption => Some(2),
        Op::Xml(function) => Some(function.arity()),
        Op::Charset(function) => Some(function.arity()),
        Op::Frames(function) if native_frames_function(*function) => Some(function.arity()),
        _ => None,
    }
    .filter(|arity| *arity <= NATIVE_BRIDGE_MAX_ARGUMENTS)
}

pub(crate) fn native_bridge_operation(op: &Op) -> Option<i64> {
    if native_host_arity(op).is_some() {
        return Some(NATIVE_BRIDGE_FRAMES);
    }
    match op {
        Op::JsonTryText => Some(NATIVE_BRIDGE_JSON_TRY_TEXT),
        Op::JsonTryGet => Some(NATIVE_BRIDGE_JSON_TRY_GET),
        Op::JsonTryInt => Some(NATIVE_BRIDGE_JSON_TRY_INT),
        Op::JsonParse => Some(NATIVE_BRIDGE_JSON_PARSE),
        Op::FileNextLine => Some(NATIVE_BRIDGE_FILE_NEXT_LINE),
        Op::Args => Some(NATIVE_BRIDGE_ARGS),
        Op::Equal | Op::NotEqual => Some(NATIVE_BRIDGE_TEXT_EQUAL),
        Op::PrintErr => Some(NATIVE_BRIDGE_PRINT_ERR),
        Op::MakeTypedMap(_) => Some(NATIVE_BRIDGE_MAKE_TYPED_MAP),
        Op::JsonArray => Some(NATIVE_BRIDGE_JSON_ARRAY),
        Op::MapKeys => Some(NATIVE_BRIDGE_MAP_KEYS),
        Op::JsonIndex => Some(NATIVE_BRIDGE_JSON_INDEX),
        Op::TextChars => Some(NATIVE_BRIDGE_TEXT_CHARS),
        Op::JsonGet => Some(NATIVE_BRIDGE_JSON_GET),
        Op::JsonStringify => Some(NATIVE_BRIDGE_JSON_STRINGIFY),
        Op::Add => Some(NATIVE_BRIDGE_TEXT_CONCAT),
        Op::JsonObject => Some(NATIVE_BRIDGE_JSON_OBJECT),
        Op::Index => Some(NATIVE_BRIDGE_MAP_INDEX),
        Op::MapSet => Some(NATIVE_BRIDGE_MAP_SET),
        Op::JsonInt => Some(NATIVE_BRIDGE_JSON_INT),
        Op::MapHas => Some(NATIVE_BRIDGE_MAP_HAS),
        Op::JsonText => Some(NATIVE_BRIDGE_JSON_TEXT),
        Op::FileOpenLines => Some(NATIVE_BRIDGE_FILE_OPEN_LINES),
        Op::FileClose => Some(NATIVE_BRIDGE_FILE_CLOSE),
        Op::TextCollapseWhitespace => Some(NATIVE_BRIDGE_TEXT_COLLAPSE_WHITESPACE),
        Op::TimeParseTimestamp => Some(NATIVE_BRIDGE_TIME_PARSE_TIMESTAMP),
        Op::TimeFormatUtc => Some(NATIVE_BRIDGE_TIME_FORMAT_UTC),
        Op::TextSlice => Some(NATIVE_BRIDGE_TEXT_SLICE),
        Op::TextFind => Some(NATIVE_BRIDGE_TEXT_FIND),
        Op::TextSplit => Some(NATIVE_BRIDGE_TEXT_SPLIT),
        Op::TextReplace => Some(NATIVE_BRIDGE_TEXT_REPLACE),
        Op::TextTrim => Some(NATIVE_BRIDGE_TEXT_TRIM),
        Op::TextJoin => Some(NATIVE_BRIDGE_TEXT_JOIN),
        Op::Length => Some(NATIVE_BRIDGE_TEXT_LENGTH),
        Op::NumberToText => Some(NATIVE_BRIDGE_NUMBER_TO_TEXT),
        Op::Show(_) | Op::Format(_) => Some(NATIVE_BRIDGE_SHOW),
        Op::TextLower => Some(NATIVE_BRIDGE_TEXT_LOWER),
        Op::TextUpper => Some(NATIVE_BRIDGE_TEXT_UPPER),
        Op::JsonSetLocal(_) => Some(NATIVE_BRIDGE_JSON_SET_LOCAL),
        Op::JsonPushLocal(_) => Some(NATIVE_BRIDGE_JSON_PUSH_LOCAL),
        Op::ArraySetLocal(_) => Some(NATIVE_BRIDGE_ARRAY),
        Op::MakeRecord(_, _) => Some(NATIVE_BRIDGE_MAKE_RECORD),
        Op::GetField(_, _) => Some(NATIVE_BRIDGE_GET_FIELD),
        Op::Array(function, _) if native_array_function(*function) => Some(NATIVE_BRIDGE_ARRAY),
        Op::List(function) if native_list_function(*function) => Some(NATIVE_BRIDGE_LIST),
        Op::Collection(function) | Op::CollectionLocal(function, _)
            if native_collection_arguments(*function).is_some() =>
        {
            Some(NATIVE_BRIDGE_COLLECTION)
        }
        _ => None,
    }
}

/// The list functions machine code runs through the runtime: every one but `list_argsort`,
/// whose comparisons charge the step budget and so must run once, in the interpreter. They work
/// on lists of `Int`, `Float64` and `Text`, which the type check in `type_states` enforces.
pub(crate) fn native_list_function(function: guion_model::ListFunction) -> bool {
    !matches!(function, guion_model::ListFunction::Argsort)
}

/// The array functions machine code runs through the runtime: every one. Each calls the same
/// kernel the interpreter calls, with the same charges. A kernel that may overwrite an operand's
/// buffer when nothing else holds the array (`array_set`, the element-wise kernels) is only run
/// there when `array_reuse_plan` proves, for each such operand, whether the interpreter would
/// find it held once or more than once; a function where that cannot be proved stays in the
/// interpreter.
pub(crate) fn native_array_function(_function: guion_model::ArrayFunction) -> bool {
    true
}

/// The frames functions machine code runs through the runtime: the pure time operations of two
/// operands (`time_local_datetime`, `time_zone_offset`, `parse_timestamp_with`), which a loop over
/// timestamps calls. The runtime runs the interpreter's own function over decoded operands, with
/// the same charges.
// The functions of Frames that machine code calls through the bridge. The bridge takes at most `NATIVE_BRIDGE_MAX_ARGUMENTS` arguments
// (`frames_1` to `frames_8`); a function with more is not native, and runs in the interpreter's tier.
pub(crate) const NATIVE_BRIDGE_MAX_ARGUMENTS: usize = 8;

pub(crate) fn native_frames_function(function: guion_model::FramesFunction) -> bool {
    function.arity() <= NATIVE_BRIDGE_MAX_ARGUMENTS
        && matches!(
            function,
            guion_model::FramesFunction::TimeLocalDatetime
                | guion_model::FramesFunction::TimeZoneOffset
                | guion_model::FramesFunction::TimeParseTimestampWith
                | guion_model::FramesFunction::TextEntryInts
                | guion_model::FramesFunction::TextEntryMap
                | guion_model::FramesFunction::TextEntryMask
                | guion_model::FramesFunction::TextDictionary
                | guion_model::FramesFunction::FormatInstants
                | guion_model::FramesFunction::JsonReadColumns
                | guion_model::FramesFunction::CsvReadColumnsBytes
                | guion_model::FramesFunction::RenderRows
                | guion_model::FramesFunction::TextParseColumn
                | guion_model::FramesFunction::HtmlParse
                | guion_model::FramesFunction::XlsxSheet
                | guion_model::FramesFunction::XlsxSharedStrings
                | guion_model::FramesFunction::RuntimeLimit
                | guion_model::FramesFunction::BytesGather
                | guion_model::FramesFunction::BytesTextColumn
                | guion_model::FramesFunction::SasExpand
                | guion_model::FramesFunction::SasPages
                | guion_model::FramesFunction::Moments
                | guion_model::FramesFunction::RoundEven
                | guion_model::FramesFunction::RunningExtreme
                | guion_model::FramesFunction::ArrowColumn
                | guion_model::FramesFunction::XmlRows
                | guion_model::FramesFunction::HtmlTable
                | guion_model::FramesFunction::ArrowText
                | guion_model::FramesFunction::PackedText
        )
}

/// How many words a function of a map or set takes when machine code runs it through the
/// runtime: its operands, and for one that changes a map or set whether something else in the
/// function holds it, or for one that makes a list the type of the list. `None` for one that
/// works on the list itself.
pub(crate) fn native_collection_arguments(
    function: guion_model::CollectionFunction,
) -> Option<usize> {
    use guion_model::CollectionFunction;
    match function {
        CollectionFunction::SetFromList => Some(1),
        CollectionFunction::MapValues
        | CollectionFunction::IntMapKeys
        | CollectionFunction::IntMapValues => Some(2),
        changed if collections::updates_value(changed) => Some(3),
        _ => None,
    }
}

fn native_direct_operation_index(op: &Op) -> Option<usize> {
    // Slots 46 to 53 hold host operations by their number of operands, and 59 those with none.
    if let Some(arity) = native_host_arity(op) {
        return Some(if arity == 0 { 59 } else { 45 + arity });
    }
    match op {
        Op::JsonParse => Some(0),
        Op::JsonTryText => Some(1),
        Op::JsonTryGet => Some(2),
        Op::JsonTryInt => Some(3),
        Op::FileNextLine => Some(4),
        Op::GetField(_, _) => Some(5),
        Op::Args => Some(6),
        Op::Equal | Op::NotEqual => Some(7),
        Op::PrintErr => Some(8),
        Op::MakeTypedMap(_) => Some(9),
        Op::JsonArray => Some(10),
        Op::MapKeys => Some(11),
        Op::JsonIndex => Some(12),
        Op::TextChars => Some(13),
        Op::JsonGet => Some(14),
        Op::JsonStringify => Some(15),
        Op::Add => Some(16),
        Op::JsonObject => Some(17),
        Op::Index => Some(18),
        Op::MapSet => Some(19),
        Op::JsonInt => Some(20),
        Op::MapHas => Some(21),
        Op::JsonText => Some(22),
        Op::FileOpenLines => Some(23),
        Op::FileClose => Some(24),
        Op::TextCollapseWhitespace => Some(25),
        Op::TimeParseTimestamp => Some(26),
        Op::TimeFormatUtc => Some(27),
        Op::TextSlice => Some(28),
        Op::JsonSetLocal(_) => Some(29),
        Op::JsonPushLocal(_) => Some(30),
        Op::TextFind => Some(31),
        Op::TextSplit => Some(32),
        Op::TextReplace => Some(33),
        Op::TextTrim => Some(34),
        Op::TextJoin => Some(35),
        Op::Length => Some(36),
        // Slots 37..=39 hold arities 1 to 3; arity 0 would alias `Length` and 4 or more would run
        // past the table, so anything else is not a direct operation.
        Op::Array(function, _)
            if native_array_function(*function) && (1..=3).contains(&function.arity()) =>
        {
            Some(36 + function.arity())
        }
        // `set a = array_set(a, i, v)` is `array_set`, whose arity is 3.
        Op::ArraySetLocal(_) => Some(39),
        // Slots 40..=42 hold list functions of arity 1 to 3.
        Op::List(function) if native_list_function(*function) => Some(39 + function.arity()),
        // Slots 56 to 58 hold the functions of maps and sets, by how many words they take.
        Op::Collection(function) | Op::CollectionLocal(function, _) => {
            native_collection_arguments(*function).map(|arguments| 55 + arguments)
        }
        Op::NumberToText => Some(43),
        Op::TextLower => Some(44),
        Op::TextUpper => Some(45),
        // Slots 54 and 55 hold the show instructions of one and two operands.
        Op::Show(_) | Op::Format(_) => guion_vm_core::show_arity(op).map(|arity| 53 + arity),
        _ => None,
    }
}

fn native_constant_integer_operand(
    function: &Function,
    ip: usize,
    leaders: &[Option<usize>],
) -> Option<i64> {
    if ip == 0 || leaders.get(ip).is_some_and(Option::is_some) {
        return None;
    }
    match &function.code.get(ip - 1)?.op {
        Op::Const(Value::Int(value)) => value.to_i64(),
        Op::Negate if ip >= 2 && leaders.get(ip - 1).is_some_and(Option::is_none) => {
            match &function.code.get(ip - 2)?.op {
                Op::Const(Value::Int(value)) => value.to_i64()?.checked_neg(),
                _ => None,
            }
        }
        _ => None,
    }
}

fn native_integer_overflow_operation_at(
    op: &Op,
    stack: &[Type],
    function: &Function,
    ip: usize,
    leaders: &[Option<usize>],
) -> bool {
    let can_overflow = match op {
        Op::Add | Op::Subtract | Op::Multiply | Op::Divide => {
            stack.len() >= 2 && stack[stack.len() - 2..] == [Type::Int, Type::Int]
        }
        Op::IntegerDivide | Op::FloorDivide => {
            stack.len() >= 2 && stack[stack.len() - 2..] == [Type::Int, Type::Int]
        }
        Op::Negate => stack.last() == Some(&Type::Int),
        _ => false,
    };
    if !can_overflow {
        return false;
    }
    match op {
        Op::Divide | Op::IntegerDivide | Op::FloorDivide
            if native_constant_integer_operand(function, ip, leaders)
                .is_some_and(|divisor| divisor != -1) =>
        {
            return false;
        }
        Op::Negate
            if native_constant_integer_operand(function, ip, leaders)
                .is_some_and(|value| value != i64::MIN) =>
        {
            return false;
        }
        _ => {}
    }
    true
}

/// What the runtime is given to set an entry of a map: the map, the key, the value, who else
/// holds the map, and the map and key it is about to be put back under (0 for none).
pub(crate) const MAP_SET_ARGUMENTS: usize = 6;

fn native_direct_argument_count(op: &Op) -> Option<usize> {
    if let Some(arity) = native_host_arity(op) {
        return Some(arity);
    }
    match op {
        Op::JsonTryGet => Some(2),
        Op::JsonTryText | Op::JsonTryInt | Op::JsonParse | Op::FileNextLine => Some(1),
        Op::Args => Some(0),
        Op::Equal | Op::NotEqual => Some(2),
        Op::PrintErr => Some(1),
        Op::MakeTypedMap(_) => Some(0),
        Op::JsonArray => Some(0),
        Op::MapKeys => Some(1),
        Op::JsonIndex => Some(2),
        Op::TextChars => Some(1),
        Op::JsonGet => Some(2),
        Op::JsonStringify => Some(1),
        Op::Add => Some(2),
        Op::JsonObject => Some(0),
        Op::Index => Some(2),
        Op::MapSet => Some(MAP_SET_ARGUMENTS),
        Op::JsonInt => Some(1),
        Op::MapHas => Some(2),
        Op::JsonText => Some(1),
        Op::FileOpenLines => Some(1),
        Op::FileClose => Some(1),
        Op::TextCollapseWhitespace => Some(1),
        Op::TimeParseTimestamp => Some(1),
        Op::TimeFormatUtc => Some(1),
        Op::TextSlice => Some(3),
        Op::TextFind | Op::TextReplace => Some(3),
        Op::TextSplit | Op::TextJoin => Some(2),
        Op::TextTrim | Op::Length | Op::NumberToText | Op::TextLower | Op::TextUpper => Some(1),
        Op::Array(function, _) => Some(function.arity()),
        Op::Show(_) | Op::Format(_) => guion_vm_core::show_arity(op),
        Op::ArraySetLocal(_) => Some(3),
        Op::List(function) => Some(function.arity()),
        Op::Collection(function) | Op::CollectionLocal(function, _) => {
            native_collection_arguments(*function)
        }
        _ => None,
    }
}

/// The tag of a row item (a list of Int, Float64, Bool or Text) in the type word of a
/// higher-order operation: `NATIVE_ROW_TAG_BASE` plus the tag of the row's items, and 4 for text.
const NATIVE_ROW_TAG_BASE: i64 = 0x10;

fn native_higher_order_row_tag(ty: &Type) -> Option<i64> {
    let Type::List(item) = ty else {
        return None;
    };
    Some(
        NATIVE_ROW_TAG_BASE
            + match **item {
                Type::Int => NATIVE_BRIDGE_TAG_INT,
                Type::Float64 => NATIVE_BRIDGE_TAG_FLOAT,
                Type::Bool => NATIVE_BRIDGE_TAG_BOOL,
                Type::Text => NATIVE_BRIDGE_TAG_HANDLE,
                _ => return None,
            },
    )
}

/// The tag of a record of scalars in the type word of a higher-order operation or a sort: this
/// plus the record's index among the artifact's records.
const NATIVE_RECORD_ITEM_TAG_BASE: i64 = 0x40;

fn native_record_item_tag(ty: &Type, records: &[guion_model::RecordDefinition]) -> Option<i64> {
    let index = scalar_record_index(ty, records)?;
    let tag = NATIVE_RECORD_ITEM_TAG_BASE.checked_add(i64::try_from(index).ok()?)?;
    (tag <= 0xFF).then_some(tag)
}

/// The tag of any other record (one with a Text, Array or other field, or a list field) in the
/// type word of a higher-order operation: this plus the record's index. The host walks such a
/// list as the interpreter's values.
const NATIVE_VALUE_RECORD_TAG_BASE: i64 = 0x100;

/// The width of one tag in the type word of a higher-order operation.
pub(crate) const NATIVE_HIGHER_ORDER_TAG_BITS: u32 = 16;
pub(crate) const NATIVE_HIGHER_ORDER_TAG_MASK: i64 = (1 << NATIVE_HIGHER_ORDER_TAG_BITS) - 1;

fn native_value_record_tag(ty: &Type, records: &[guion_model::RecordDefinition]) -> Option<i64> {
    let Type::Record(name) = ty else {
        return None;
    };
    let index = records.iter().position(|record| record.name == *name)?;
    let tag = NATIVE_VALUE_RECORD_TAG_BASE.checked_add(i64::try_from(index).ok()?)?;
    (tag <= NATIVE_HIGHER_ORDER_TAG_MASK).then_some(tag)
}

/// The tag of an item or a carried value in the type word of a higher-order operation.
fn native_higher_order_tag(ty: &Type, records: &[guion_model::RecordDefinition]) -> i64 {
    native_record_item_tag(ty, records)
        .or_else(|| native_value_record_tag(ty, records))
        .or_else(|| native_higher_order_row_tag(ty))
        .unwrap_or_else(|| native_bridge_tag(ty))
}

/// The packed type word of a higher-order operation: the item's tag, then the carried value's.
pub(crate) fn native_higher_order_types_word(
    item: &Type,
    carried: &Type,
    records: &[guion_model::RecordDefinition],
) -> i64 {
    native_higher_order_tag(item, records)
        | (native_higher_order_tag(carried, records) << NATIVE_HIGHER_ORDER_TAG_BITS)
}

/// The type a tag from `native_higher_order_tag` stands for (a scalar, a record of scalars, or a
/// row), if it is one.
pub(crate) fn native_higher_order_tag_type(
    tag: i64,
    records: &[guion_model::RecordDefinition],
) -> Option<Type> {
    if tag >= NATIVE_VALUE_RECORD_TAG_BASE {
        let definition = records.get(usize::try_from(tag - NATIVE_VALUE_RECORD_TAG_BASE).ok()?)?;
        return Some(Type::Record(definition.name.to_string()));
    }
    if tag >= NATIVE_RECORD_ITEM_TAG_BASE {
        let definition = records.get(usize::try_from(tag - NATIVE_RECORD_ITEM_TAG_BASE).ok()?)?;
        let ty = Type::Record(definition.name.to_string());
        scalar_record_index(&ty, records)?;
        return Some(ty);
    }
    let scalar = |tag: i64| match tag {
        NATIVE_BRIDGE_TAG_INT => Some(Type::Int),
        NATIVE_BRIDGE_TAG_FLOAT => Some(Type::Float64),
        NATIVE_BRIDGE_TAG_BOOL => Some(Type::Bool),
        _ => None,
    };
    match tag.checked_sub(NATIVE_ROW_TAG_BASE) {
        Some(inner) if inner > 0 => match inner {
            NATIVE_BRIDGE_TAG_HANDLE => Some(Type::List(Box::new(Type::Text))),
            other => scalar(other).map(|item| Type::List(Box::new(item))),
        },
        _ => scalar(tag),
    }
}

fn native_bridge_tag(ty: &Type) -> i64 {
    match ty {
        Type::Int => NATIVE_BRIDGE_TAG_INT,
        Type::Float64 => NATIVE_BRIDGE_TAG_FLOAT,
        Type::Bool => NATIVE_BRIDGE_TAG_BOOL,
        _ => NATIVE_BRIDGE_TAG_HANDLE,
    }
}

// A native-layout record is a block of 64-bit words, one per scalar or list field. A field that
// holds another record whose fields are all scalars (or such records, nested) is stored inline as
// that record's words, so reading it needs no allocation and returning the outer record copies
// the whole value. Lists are allowed only at the outer level.
const MAX_NESTED_RECORD_DEPTH: usize = 8;

/// A row: a list of `Int`, `Float64`, `Bool` or `Text`, held by a list of rows as the handle of
/// its own descriptor.
fn native_row_type(ty: &Type) -> bool {
    matches!(ty, Type::List(item) if matches!(**item, Type::Int | Type::Float64 | Type::Bool | Type::Text))
}

/// A list an `Option` or `Result` can hold that machine code reads out and carries across a loop
/// safepoint: a list of `Int`, `Float64`, `Bool` or `Text`, or a list of such rows.
pub(crate) fn native_adoptable_list(ty: &Type) -> bool {
    matches!(ty, Type::List(item)
        if matches!(**item, Type::Int | Type::Float64 | Type::Bool | Type::Text)
            || native_row_type(item))
}

fn native_scalar(ty: &Type) -> bool {
    matches!(ty, Type::Int | Type::Float64 | Type::Bool)
}

fn native_record_words_at(
    record: &guion_model::RecordDefinition,
    records: &[guion_model::RecordDefinition],
    depth: usize,
) -> Option<usize> {
    if depth > MAX_NESTED_RECORD_DEPTH {
        return None;
    }
    record.fields.iter().try_fold(0_usize, |words, field| {
        let field_words = match &field.ty {
            ty if native_scalar(ty) => 1,
            Type::List(item) if depth == 0 && native_scalar(item) => 1,
            Type::Record(_) => {
                native_record_words_at(inline_record(&field.ty, records)?, records, depth + 1)?
            }
            _ => return None,
        };
        words.checked_add(field_words)
    })
}

fn inline_record<'a>(
    ty: &Type,
    records: &'a [guion_model::RecordDefinition],
) -> Option<&'a guion_model::RecordDefinition> {
    match ty {
        Type::Record(name) => records.iter().find(|record| record.name == *name),
        _ => None,
    }
}

/// The number of words a native-layout record occupies, or `None` if it has no native layout.
pub(crate) fn native_record_words(
    record: &guion_model::RecordDefinition,
    records: &[guion_model::RecordDefinition],
) -> Option<usize> {
    native_record_words_at(record, records, 0)
}

pub(crate) fn native_record_has_native_layout(
    record: &guion_model::RecordDefinition,
    records: &[guion_model::RecordDefinition],
) -> bool {
    native_record_words(record, records).is_some()
}

/// The word offset of `field` within a native-layout record.
pub(crate) fn native_record_field_offset(
    record: &guion_model::RecordDefinition,
    field: usize,
    records: &[guion_model::RecordDefinition],
) -> Option<usize> {
    record
        .fields
        .get(..field)?
        .iter()
        .try_fold(0_usize, |offset, field| {
            let words = match inline_record(&field.ty, records) {
                Some(nested) => native_record_words_at(nested, records, 1)?,
                None => 1,
            };
            offset.checked_add(words)
        })
}

/// The record stored inline in a field of type `ty`, if any.
pub(crate) fn native_inline_record<'a>(
    ty: &Type,
    records: &'a [guion_model::RecordDefinition],
) -> Option<&'a guion_model::RecordDefinition> {
    inline_record(ty, records).filter(|record| native_record_words_at(record, records, 1).is_some())
}

/// The scalar and list types of a native-layout record's words, nested records flattened.
fn native_record_word_types(
    record: &guion_model::RecordDefinition,
    records: &[guion_model::RecordDefinition],
    out: &mut Vec<Type>,
) {
    for field in &record.fields {
        match native_inline_record(&field.ty, records) {
            Some(nested) => native_record_word_types(nested, records, out),
            None => out.push(field.ty.clone()),
        }
    }
}

/// Encodes a record stored inline (scalars only) as its words.
pub(crate) fn encode_inline_native_record(
    value: &Value,
    record: &guion_model::RecordDefinition,
    records: &[guion_model::RecordDefinition],
    out: &mut Vec<i64>,
) -> Option<()> {
    let Value::Record(name, fields) = value else {
        return None;
    };
    if *name != record.name || fields.len() != record.fields.len() {
        return None;
    }
    for (value, field) in fields.iter().zip(&record.fields) {
        match (value, &field.ty) {
            (Value::Int(value), Type::Int) => out.push(value.to_i64()?),
            (Value::Float64(value), Type::Float64) => out.push(value.get().to_bits() as i64),
            (Value::Bool(value), Type::Bool) => out.push(i64::from(*value)),
            (value, ty) => encode_inline_native_record(
                value,
                native_inline_record(ty, records)?,
                records,
                out,
            )?,
        }
    }
    Some(())
}

/// Decodes a record stored inline (scalars only) from its words.
pub(crate) fn decode_inline_native_record(
    words: &[i64],
    record: &guion_model::RecordDefinition,
    records: &[guion_model::RecordDefinition],
) -> Option<Value> {
    let mut fields = Vec::new();
    fields.try_reserve_exact(record.fields.len()).ok()?;
    let mut offset = 0;
    for field in &record.fields {
        let word = *words.get(offset)?;
        let value = match &field.ty {
            Type::Int => Value::Int(guion_model::BigInt::from_i64(word)),
            Type::Float64 => {
                Value::Float64(guion_model::Float64::new(f64::from_bits(word as u64))?)
            }
            Type::Bool => Value::Bool(word != 0),
            ty => {
                let nested = native_inline_record(ty, records)?;
                let words_needed = native_record_words_at(nested, records, 1)?;
                let value = decode_inline_native_record(
                    words.get(offset..offset.checked_add(words_needed)?)?,
                    nested,
                    records,
                )?;
                offset += words_needed;
                fields.push(value);
                continue;
            }
        };
        offset += 1;
        fields.push(value);
    }
    Some(Value::Record(
        record.name.clone(),
        guion_model::Shared::new(fields),
    ))
}

/// Whether a value of type `ty` can hold a value of the type `target`, a map or a set, inside it.
fn may_contain_value(ty: &Type, target: &Type, records: &[guion_model::RecordDefinition]) -> bool {
    fn visit<'a>(
        ty: &'a Type,
        target: &Type,
        records: &'a [guion_model::RecordDefinition],
        visited: &mut Vec<&'a str>,
    ) -> bool {
        let mut inside =
            |inner: &'a Type| inner == target || visit(inner, target, records, visited);
        match ty {
            Type::Map(item) | Type::List(item) | Type::Option(item) => inside(item),
            Type::Result(ok, err) => inside(ok) || inside(err),
            Type::Record(name) if !visited.contains(&name.as_str()) => {
                visited.push(name.as_str());
                records
                    .iter()
                    .find(|record| record.name == *name)
                    .is_some_and(|record| {
                        record.fields.iter().any(|field| {
                            field.ty == *target || visit(&field.ty, target, records, visited)
                        })
                    })
            }
            _ => false,
        }
    }

    visit(ty, target, records, &mut Vec::new())
}

/// Whether a constant of the program holds a value of the type `target` inside another value:
/// one read out of it is held by the program, which no local shows.
fn constants_contain_value(
    functions: &[Function],
    target: &Type,
    records: &[guion_model::RecordDefinition],
) -> bool {
    functions.iter().any(|function| {
        function.code.iter().any(|instruction| {
            matches!(&instruction.op, Op::Constant(constant)
                if may_contain_value(&constant.ty, target, records))
        })
    })
}

/// The map that the map changed by the `MapSet` at `ip` is an entry of, when what comes next puts
/// it back there: `set outer = map_set(outer, key, map_set(outer[key], ..))`, or the same with a
/// name for the entry. The interpreter changes such a map in both at once.
struct NestedParent {
    slot: usize,
    key: ParentKey,
}

enum ParentKey {
    /// The map and the key are on the stack, below the operands of the inner update.
    Stacked,
    Local(usize),
    /// The instruction that leaves it.
    Constant(usize),
}

fn nested_map_parent(function: &Function, ip: usize) -> Option<NestedParent> {
    let op = |at: usize| function.code.get(at).map(|instruction| &instruction.op);
    match op(ip + 1)? {
        Op::MapSet => match op(ip + 2)? {
            Op::Store(slot) => Some(NestedParent {
                slot: *slot,
                key: ParentKey::Stacked,
            }),
            _ => None,
        },
        Op::Store(child) => {
            let mut at = ip + 2;
            for _ in 0..16 {
                match op(at)? {
                    Op::Jump(target) => at = *target,
                    Op::Load(slot) if slot != child => {
                        let key = match op(at + 1)? {
                            Op::Load(key) => ParentKey::Local(*key),
                            Op::Const(Value::Text(_)) => ParentKey::Constant(at + 1),
                            _ => return None,
                        };
                        let back = matches!(op(at + 2)?, Op::Load(held) if held == child)
                            && matches!(op(at + 3)?, Op::MapSet)
                            && matches!(op(at + 4)?, Op::Store(stored) if stored == slot);
                        return back.then_some(NestedParent { slot: *slot, key });
                    }
                    _ => return None,
                }
            }
            None
        }
        _ => None,
    }
}

fn may_hide_json_handle_in_native_value(ty: &Type) -> bool {
    match ty {
        Type::Json => true,
        // Native List and tagged Option/Result values keep JSON references as
        // arena handles without cloning their pointer. Maps and records materialize
        // Value nodes, so their reference counts already expose hidden JSON aliases.
        Type::List(item) | Type::Option(item) => may_hide_json_handle_in_native_value(item),
        Type::Result(ok, err) => {
            may_hide_json_handle_in_native_value(ok) || may_hide_json_handle_in_native_value(err)
        }
        _ => false,
    }
}

/// The arguments of a native call, as `invoke_raw` passes them to `call_on_own_stack`.
#[derive(Clone, Copy)]
struct NativeCallWords {
    args: *const i64,
    output: *mut i64,
    budget: *const std::ffi::c_void,
    depth: i64,
    depth_limit: i64,
    trace: *mut i64,
    arena: *mut std::ffi::c_void,
}

type NativeFunction = unsafe extern "C" fn(
    *const i64,
    *mut i64,
    *const std::ffi::c_void,
    i64,
    i64,
    *mut i64,
    *mut std::ffi::c_void,
) -> i32;

/// Whether an operation may be one whose operands end with it (`released_operands`).
pub(crate) fn releases_operands(operation: i64) -> bool {
    matches!(
        operation,
        NATIVE_BRIDGE_MAP_HAS
            | NATIVE_BRIDGE_MAP_KEYS
            | NATIVE_BRIDGE_TEXT_LENGTH
            | NATIVE_BRIDGE_MAP_INDEX
            | NATIVE_BRIDGE_MAKE_RECORD
            | NATIVE_BRIDGE_COLLECTION
    )
}

/// The runtime functions that change a list in place or a copy of it (see `native_rows`): their
/// names, and how many words each takes after the arena.
pub(crate) const COLLECTION_HELPERS: [(&str, usize); 15] = [
    ("take_row", 4),
    ("put_row", 4),
    ("rows_enter", 1),
    ("list_push_held", 4),
    ("list_set_held", 5),
    ("list_insert", 5),
    ("list_remove", 4),
    ("holds_value", 2),
    ("row_alone", 3),
    ("update_path", 3),
    ("map_list", 3),
    ("map_item", 5),
    ("lists_equal", 3),
    ("lend", 2),
    ("unlend", 1),
];

pub(crate) struct NativeSymbols {
    pub(crate) reserve_fuel: *const u8,
    pub(crate) release_fuel: *const u8,
    pub(crate) poll_cancellation: *const u8,
    pub(crate) make_list: *const u8,
    pub(crate) list_set_float_copy: *const u8,
    pub(crate) list_set_int_copy: *const u8,
    pub(crate) list_set_bool_copy: *const u8,
    pub(crate) list_set_float_local: *const u8,
    pub(crate) list_set_int_local: *const u8,
    pub(crate) list_set_bool_local: *const u8,
    pub(crate) list_push: *const u8,
    pub(crate) list_push_value: *const u8,
    pub(crate) list_push_local_counted: *const u8,
    /// The runtime functions of `COLLECTION_HELPERS`, in its order.
    pub(crate) collections: [*const u8; COLLECTION_HELPERS.len()],
    pub(crate) list_set_value: *const u8,
    pub(crate) array_f64_target: *const u8,
    pub(crate) array_f64_raise: *const u8,
    pub(crate) array_release: *const u8,
    pub(crate) array_sum_f64: *const u8,
    pub(crate) list_argsort: *const u8,
    pub(crate) charge_record: *const u8,
    /// Charges what reading a value copies.
    pub(crate) charge_copy: *const u8,
    pub(crate) charge_value_clone: *const u8,
    pub(crate) make_tagged_value: *const u8,
    pub(crate) math: *const u8,
    pub(crate) print: *const u8,
    pub(crate) direct_operations: [*const u8; NATIVE_DIRECT_OPERATION_NAMES.len()],
    pub(crate) make_record: *const u8,
    pub(crate) capture_vm_continuation: *const u8,
    pub(crate) capture_vm_continuation_fixed: *const u8,
    pub(crate) capture_vm_continuation_int2: *const u8,
    pub(crate) count_guest_branch: *const u8,
    pub(crate) loop_safepoint: *const u8,
    pub(crate) frame_mark: *const u8,
    pub(crate) flush_tick: *const u8,
    pub(crate) make_function: *const u8,
    pub(crate) resolve_function: *const u8,
    pub(crate) higher_order: *const u8,
}

/// What machine code reads of an array: its flat element count and where the elements start.
/// The array's handle in native code is the address of this descriptor, so an element read is
/// two loads and a bounds check. `value` holds the array, which keeps the buffer where it is.
#[repr(C)]
pub(crate) struct NativeArrayView {
    pub(crate) data: *const u8,
    pub(crate) len: usize,
    pub(crate) value: Value,
    /// Nothing outside the function that holds the view holds its array: set for an array a
    /// kernel made, for a parameter the interpreter handed over held once, and cleared for the
    /// length of a call by a caller that still holds it (see `ARRAY_PLAN_AT_RUN_TIME`).
    pub(crate) owned: bool,
}

/// Where the `owned` mark sits in an array view.
pub(crate) const NATIVE_ARRAY_OWNED_OFFSET: i32 =
    std::mem::offset_of!(NativeArrayView, owned) as i32;

/// Where the `owned` mark sits in each list descriptor (the three layouts agree on it).
pub(crate) const NATIVE_LIST_OWNED_OFFSET: i32 = std::mem::offset_of!(NativeIntList, owned) as i32;
const _: () = assert!(
    std::mem::offset_of!(NativeIntList, owned) == std::mem::offset_of!(NativeFloatList, owned)
        && std::mem::offset_of!(NativeIntList, owned)
            == std::mem::offset_of!(NativeHandleList, owned)
);

#[repr(C)]
pub(crate) struct NativeFloatList {
    pub(crate) data: *mut u64,
    pub(crate) len: usize,
    pub(crate) storage_id: usize,
    pub(crate) owned: bool,
    /// The interpreter finds another holder of this list (a closure captured it), so the next
    /// update in place copies it first and charges the copy, as the interpreter does; after
    /// that the list is the local's alone.
    pub(crate) copy_on_write: bool,
    /// The items are not in the arena's storage: they are in `inline`, or are a constant's.
    pub(crate) inline_storage: bool,
    /// Who holds this list as a row of a list of rows (see `native_rows`).
    pub(crate) row: u8,
    pub(crate) inline: [u64; NATIVE_INLINE_LIST_ITEMS],
}

#[repr(C)]
pub(crate) struct NativeIntList {
    pub(crate) data: *mut i64,
    pub(crate) len: usize,
    pub(crate) storage_id: usize,
    pub(crate) owned: bool,
    /// The interpreter finds another holder of this list (a closure captured it), so the next
    /// update in place copies it first and charges the copy, as the interpreter does; after
    /// that the list is the local's alone.
    pub(crate) copy_on_write: bool,
    /// As for a list of `Float64`.
    pub(crate) inline_storage: bool,
    /// Who holds this list as a row of a list of rows (see `native_rows`).
    pub(crate) row: u8,
    pub(crate) inline: [i64; NATIVE_INLINE_LIST_ITEMS],
}

#[repr(C)]
pub(crate) struct NativeHandleList {
    pub(crate) data: *mut i64,
    pub(crate) len: usize,
    pub(crate) storage_id: usize,
    pub(crate) owned: bool,
    /// The interpreter finds another holder of this list (a closure captured it), so the next
    /// update in place copies it first and charges the copy, as the interpreter does; after
    /// that the list is the local's alone.
    pub(crate) copy_on_write: bool,
    /// As for a list of `Float64`.
    pub(crate) inline_storage: bool,
    /// Who holds this list as a row of a list of rows (see `native_rows`).
    pub(crate) row: u8,
    pub(crate) inline: [i64; NATIVE_INLINE_LIST_ITEMS],
}

#[repr(C)]
pub(crate) struct NativeRecord {
    pub(crate) fields: *const i64,
    pub(crate) len: usize,
}

#[derive(Debug, Clone)]
struct NativeFunctionRejectionProfile {
    name: String,
    reason_code: String,
    reason: String,
    blocking_instruction: Option<String>,
    blocking_callee: Option<String>,
}

/// Immutable native entry points shared by parallel workers. The owning
/// `NativeBackend` stays alive on the parent instance until those workers join.
#[derive(Debug)]
pub(crate) struct NativeCode {
    #[cfg(feature = "jit")]
    _pages: jit::CodePages,
    functions: Vec<Option<usize>>,
    indirect_callable: Vec<bool>,
    effect_free: Vec<bool>,
    result_words: Vec<usize>,
    max_result_words: usize,
    vm_call_stays_in_vm: Vec<bool>,
    owner_sensitive: Vec<bool>,
    /// `map_releasing_functions`, by function.
    map_releasing: Vec<bool>,
    updates_rows: Vec<bool>,
    /// The constants the code holds the addresses of, kept for as long as the code is.
    constants: Arc<NativeConstants>,
    /// The updates inside maps the code holds the addresses of.
    #[allow(clippy::vec_box)]
    _path_plans: Vec<Box<crate::PathPlan>>,
    /// The machine stack one level of native calls can take when a compiled function is
    /// recursive, in bytes; 0 when none is.
    level_stack_bytes: usize,
    /// The call depth limit above which a native call runs on a stack of its own:
    /// `MAX_NATIVE_RECURSION_DEPTH` when a compiled function is recursive, and never otherwise.
    own_stack_above_limit: usize,
    /// The largest frame of any compiled function, with its frame record, in bytes.
    max_frame_bytes: usize,
    /// The most captured values a closure of the program carries (`native_max_captured`).
    max_captured: usize,
}

pub(crate) struct NativeOutcome {
    pub status: i32,
    pub value: i64,
    pub steps: u64,
    pub fault_ip: usize,
    pub fault_function: usize,
    pub calls: usize,
    pub trace: Vec<(usize, usize)>,
    pub allocations: usize,
    pub continuations: Vec<NativeVmContinuationFrame>,
}

impl NativeCode {
    pub(crate) fn constants(&self) -> Arc<NativeConstants> {
        Arc::clone(&self.constants)
    }

    /// The most captured values a call through a function value has room for.
    pub(crate) fn max_captured(&self) -> usize {
        self.max_captured
    }

    pub(crate) fn has_function(&self, function_index: usize) -> bool {
        self.functions
            .get(function_index)
            .is_some_and(Option::is_some)
    }

    /// Whether running a function twice, the second time after the first was abandoned, has no
    /// effect beyond its result: it prints nothing, reads nothing from outside, and calls only
    /// such functions.
    pub(crate) fn effect_free(&self, function_index: usize) -> bool {
        self.effect_free
            .get(function_index)
            .copied()
            .unwrap_or(false)
    }

    /// The address of the machine code a function value may call into, if the function has any.
    pub(crate) fn indirect_entry(&self, function_index: usize) -> Option<usize> {
        if !self.indirect_callable.get(function_index).copied()? {
            return None;
        }
        *self.functions.get(function_index)?
    }

    /// Whether the function decides between updating a list it was handed in place and copying
    /// it by who holds the list (`owner_sensitive_functions`), so a list argument the interpreter
    /// holds once enters it marked as owned.
    pub(crate) fn map_releasing(&self, function_index: usize) -> bool {
        self.map_releasing
            .get(function_index)
            .copied()
            .unwrap_or(false)
    }

    pub(crate) fn owner_sensitive(&self, function_index: usize) -> bool {
        self.owner_sensitive
            .get(function_index)
            .copied()
            .unwrap_or(false)
    }

    /// Whether a function takes rows out of lists of rows (`collections::tracks_rows`), so that
    /// the rows it is handed are marked as held by its own name for the list.
    pub(crate) fn updates_rows(&self, function_index: usize) -> bool {
        self.updates_rows
            .get(function_index)
            .copied()
            .unwrap_or(false)
    }

    pub(crate) fn vm_call_stays_in_vm(&self, function_index: usize) -> bool {
        self.vm_call_stays_in_vm
            .get(function_index)
            .copied()
            .unwrap_or(false)
    }

    /// `invoke_raw_from`, for a call that enters machine code from outside it (`OUTER`:
    /// nothing that runs machine code under the same budget made it) or from machine code.
    /// The charges of the first are measured from here until it returns
    /// (`Budget::measure_charges`); the second leaves that to the call it was made from, and
    /// is compiled without it.
    #[allow(clippy::too_many_arguments)]
    #[inline(always)]
    pub(crate) fn invoke_raw(
        &self,
        outer: bool,
        index: usize,
        args: &[i64],
        budget: *const std::ffi::c_void,
        depth: usize,
        depth_limit: usize,
        arena: &mut NativeListArena,
        scratch: &mut NativeScratch,
        fuel: RawFuel,
    ) -> Option<RawOutcome> {
        if outer {
            self.invoke_raw_from::<true>(
                index,
                args,
                budget,
                depth,
                depth_limit,
                arena,
                scratch,
                fuel,
            )
        } else {
            self.invoke_raw_from::<false>(
                index,
                args,
                budget,
                depth,
                depth_limit,
                arena,
                scratch,
                fuel,
            )
        }
    }

    /// Calls the compiled function through `scratch`'s reused trace and output buffers and
    /// refunds the fuel it did not use. The trace buffer is filled with -1 once, when it is
    /// sized: native code writes a frame before it descends into it and puts the depth back when a
    /// call succeeds, so a frame the decoder reads was written by this call.
    #[allow(clippy::too_many_arguments)]
    fn invoke_raw_from<const OUTER: bool>(
        &self,
        index: usize,
        args: &[i64],
        budget: *const std::ffi::c_void,
        depth: usize,
        depth_limit: usize,
        arena: &mut NativeListArena,
        scratch: &mut NativeScratch,
        fuel: RawFuel,
    ) -> Option<RawOutcome> {
        let pointer = *self.functions.get(index)?.as_ref()?;
        // SAFETY: the parent Instance retains the JITModule that owns this address
        // until parallel_map has joined every worker. Generated functions are
        // reentrant: invocation state is passed through these arguments.
        let function: NativeFunction = unsafe { std::mem::transmute(pointer as *const u8) };
        let trace_words = depth_limit.checked_mul(2)?.checked_add(1)?;
        if scratch.trace.len() != trace_words {
            scratch.trace.clear();
            scratch.trace.try_reserve_exact(trace_words).ok()?;
            scratch.trace.resize(trace_words, -1_i64);
        }
        *scratch.trace.last_mut()? = depth.min(i64::MAX as usize) as i64;
        let metadata_start = self.max_result_words;
        let output_words = metadata_start.checked_add(5)?;
        arena.entry_depth = depth;
        if scratch.output.len() == output_words {
            // The buffer is the right size already. A call writes its result words on success
            // and every metadata word on every exit; clear the first result word and the
            // metadata, which are all a scalar result reads.
            let output = &mut scratch.output;
            output[0] = 0;
            for word in &mut output[metadata_start..] {
                *word = 0;
            }
        } else {
            scratch.output.clear();
            scratch.output.resize(output_words, 0_i64);
        }
        // The function starts with whatever fuel it is handed in the last metadata word.
        scratch.output[metadata_start + 4] = i64::try_from(fuel.handed).unwrap_or(i64::MAX);
        let output_pointer = scratch.output.as_mut_ptr();
        let trace_pointer = scratch.trace.as_mut_ptr();
        let arena_pointer = arena as *mut NativeListArena as *mut std::ffi::c_void;
        let depth_word = depth.min(i64::MAX as usize) as i64;
        let limit_word = depth_limit.min(i64::MAX as usize) as i64;
        // Recursion under a limit deeper than the thread's stack is sure to hold runs on a stack
        // sized from the limit; a call made from inside one checks that its levels still fit.
        // The common call is made straight from here, and the other is out of line with every
        // argument passed by value: batches make this call once per element, and a closure over
        // these locals would make the common call keep them in memory.
        // What machine code charges is compared with the memory held as it adds up: its arena
        // takes room the charges do not count. A call made from machine code (an element of a
        // batch) leaves that to the call it was made from.
        let outer = OUTER && !budget.is_null();
        if outer {
            Self::measure_charges(budget, true);
        }
        let status = if depth_limit > self.own_stack_above_limit || machine_stack::on_own_stack() {
            let status = self.call_on_own_stack(
                function,
                NativeCallWords {
                    args: args.as_ptr(),
                    output: output_pointer,
                    budget,
                    depth: depth_word,
                    depth_limit: limit_word,
                    trace: trace_pointer,
                    arena: arena_pointer,
                },
                depth,
                depth_limit,
            );
            match status {
                Some(status) => status,
                None => {
                    if outer {
                        Self::measure_charges(budget, false);
                    }
                    return None;
                }
            }
        } else {
            // SAFETY: `args` and `output` are live, properly aligned arrays for this call.
            unsafe {
                function(
                    args.as_ptr(),
                    output_pointer,
                    budget,
                    depth_word,
                    limit_word,
                    trace_pointer,
                    arena_pointer,
                )
            }
        };
        if outer {
            Self::measure_charges(budget, false);
        }
        let output = &scratch.output;
        let unused_fuel = output[metadata_start + 4].max(0) as u64;
        if unused_fuel > 0 && !budget.is_null() && !fuel.keep_unused {
            // SAFETY: the caller passes a pointer to the live Budget for the whole call.
            unsafe { (*(budget as *const guion_vm_core::Budget)).refund(unused_fuel) };
        }
        Some(RawOutcome {
            unused_fuel,
            status,
            value: output[0],
            steps: output[metadata_start].max(0) as u64,
            fault_ip: output[metadata_start + 1].max(0) as usize,
            fault_function: output[metadata_start + 2].max(0) as usize,
            calls: output[metadata_start + 3].max(0) as usize,
        })
    }

    /// Says that machine code runs under `budget` from here (`on`), or no longer does.
    #[cold]
    #[inline(never)]
    fn measure_charges(budget: *const std::ffi::c_void, on: bool) {
        // SAFETY: the caller passes a non-null pointer to the live Budget for the whole call.
        unsafe { (*(budget as *const guion_vm_core::Budget)).measure_charges(on) };
    }

    /// The words a record-returning call left in the scratch output, as its result.
    pub(crate) fn result_words<'a>(
        &self,
        index: usize,
        scratch: &'a NativeScratch,
    ) -> Option<&'a [i64]> {
        scratch.output.get(..*self.result_words.get(index)?)
    }

    /// Runs a native call on a stack sized from the call depth limit (see `machine_stack`), or
    /// `None` when there is not room for it. Kept out of line: the call on the thread's own
    /// stack is the common one, and batches make it once per element.
    #[cold]
    #[inline(never)]
    fn call_on_own_stack(
        &self,
        function: NativeFunction,
        words: NativeCallWords,
        depth: usize,
        depth_limit: usize,
    ) -> Option<i32> {
        let level = self.level_stack_bytes.max(self.max_frame_bytes);
        // SAFETY: the pointers are the live arrays and state `invoke_raw` passes for this call.
        let call = || unsafe {
            function(
                words.args,
                words.output,
                words.budget,
                words.depth,
                words.depth_limit,
                words.trace,
                words.arena,
            )
        };
        machine_stack::with_stack(
            machine_stack::bytes_needed(depth, depth_limit, level)?,
            call,
        )
    }

    /// The full outcome of a call `invoke_raw` made: the trace and, when asked, the result words.
    pub(crate) fn outcome(
        &self,
        raw: RawOutcome,
        depth: usize,
        arena: &mut NativeListArena,
        scratch: &mut NativeScratch,
    ) -> Option<NativeOutcome> {
        let trace_depth = usize::try_from(*scratch.trace.last()?).ok()?;
        let trace = scratch
            .trace
            .as_slice()
            .as_chunks::<2>()
            .0
            .iter()
            .skip(depth)
            .take(trace_depth.saturating_sub(depth))
            .take_while(|frame| frame[0] >= 0 && frame[1] >= 0)
            .map(|frame| (frame[0] as usize, frame[1] as usize))
            .collect();
        if raw.status != 0 {
            // A failed call can leave frames of its own behind; the next call starts clean.
            scratch.trace.fill(-1);
        }
        Some(NativeOutcome {
            status: raw.status,
            value: raw.value,
            steps: raw.steps,
            fault_ip: raw.fault_ip,
            fault_function: raw.fault_function,
            calls: raw.calls,
            trace,
            allocations: arena.charged_bytes,
            continuations: std::mem::take(&mut arena.native_vm_continuations),
        })
    }
}

/// Buffers a caller reuses across calls into machine code.
#[derive(Default)]
pub(crate) struct NativeScratch {
    trace: Vec<i64>,
    output: Vec<i64>,
}

/// The largest trace buffer a pooled entry keeps, in words: room for a call depth limit of 2048
/// (two words per frame and one for the depth), eight times the default of 128. An entry whose
/// buffer grew past this because of an unusually deep limit is dropped, not pooled.
pub(crate) const NATIVE_TRACE_WORDS_KEPT: usize = 2048 * 2 + 1;

impl NativeScratch {
    /// True when the trace buffer is larger than a pooled entry should hold on to.
    pub(crate) fn is_oversized(&self) -> bool {
        self.trace.capacity() > NATIVE_TRACE_WORDS_KEPT
    }
}

/// The fuel a raw call starts with and what becomes of the part it does not use.
#[derive(Clone, Copy)]
pub(crate) struct RawFuel {
    /// Fuel already taken from the budget that the function may spend before reserving more.
    pub handed: u64,
    /// The unused fuel stays with the caller (it is in `RawOutcome::unused_fuel`) instead of
    /// going back to the budget.
    pub keep_unused: bool,
}

/// What a call returned, before any decoding.
#[derive(Clone, Copy)]
pub(crate) struct RawOutcome {
    /// The fuel the function did not use. It has gone back to the budget unless the call kept it.
    pub unused_fuel: u64,
    pub status: i32,
    pub value: i64,
    pub steps: u64,
    pub fault_ip: usize,
    pub fault_function: usize,
    pub calls: usize,
}

/// The types before an instruction. Few instructions change a local, so the rows of locals are
/// shared: a row is copied where one changes.
struct TypeState {
    stack: Vec<Type>,
    locals: Rc<Vec<Option<Type>>>,
}

/// The types an instruction is reached with, in the rows `NativeTypeStates` hands on.
#[derive(Clone)]
struct ReachedTypes {
    stack: Rc<Vec<Type>>,
    locals: Rc<Vec<Option<Type>>>,
}

struct NativeTypeStates {
    stored: StoredLocals,
    stack_at_ip: Vec<Option<Rc<Vec<Type>>>>,
    locals_at_ip: Vec<Option<Rc<Vec<Option<Type>>>>>,
    /// The function's updates find who holds a list by comparing its names (`compared_locals`), so
    /// its lists are not handed to the interpreter one by one when machine code is left.
    compares_lists: bool,
}

/// The first text `Add` whose left operand was loaded from the local its result is stored
/// back into, as `set s = s + piece` compiles.
fn text_append_to_local(function: &Function, types: &NativeTypeStates) -> Option<usize> {
    let depth_at = |ip: usize| types.stack_at_ip.get(ip)?.as_ref().map(|stack| stack.len());
    function
        .code
        .windows(2)
        .enumerate()
        .find_map(|(add_ip, pair)| {
            let (Op::Add, Op::Store(slot)) = (&pair[0].op, &pair[1].op) else {
                return None;
            };
            let stack = types.stack_at_ip.get(add_ip)?.as_ref()?;
            if stack.last() != Some(&Type::Text) {
                return None;
            }
            let left_depth = stack.len().checked_sub(2)?;
            // Walk back to the instruction that pushed the left operand: the nearest one that
            // starts at its depth, with the operand left in place by everything after it.
            let mut ip = add_ip;
            while ip > 0 {
                ip -= 1;
                let depth = depth_at(ip)?;
                if depth < left_depth {
                    return None;
                }
                if depth == left_depth {
                    // A local machine code owns is appended to in place there too.
                    let owned = || {
                        let depths = stack_depths(function)?;
                        let mut targets = vec![false; function.code.len()];
                        for instruction in &function.code {
                            if let Op::Jump(target) | Op::JumpIfFalse(target) = instruction.op {
                                *targets.get_mut(target)? = true;
                            }
                        }
                        text_temporary_operands(function)
                            .get(add_ip)
                            .map(|bits| bits & 4 != 0)
                            .filter(|owned| *owned)
                            .map(|_| text_local_owned(function, &depths, &targets, *slot).is_ok())
                    };
                    return (matches!(function.code[ip].op, Op::Load(source) if source == *slot)
                        && owned() != Some(true))
                    .then_some(add_ip);
                }
            }
            None
        })
}

/// For each text concatenation (`Op::Add`), which of its operands are temporaries: bit 0 the
/// left, bit 1 the right. An operand is a temporary when the instruction that made it is a
/// conversion of a number to text or another concatenation, in the same straight run of code,
/// so the concatenation is the only thing that reads it and nothing else holds its handle.
///
/// Bit 2 marks `set s = s + piece` (and `return s + piece`) on a text local machine code owns
/// (see `text_local_owned`): the concatenation appends to the local's text in place, as the
/// interpreter does.
pub(crate) fn text_temporary_operands(function: &Function) -> Vec<u8> {
    let count = function.code.len();
    let mut plan = vec![0_u8; count];
    let Some(depths) = stack_depths(function) else {
        return plan;
    };
    let mut targets = vec![false; count];
    for instruction in &function.code {
        if let Op::Jump(target) | Op::JumpIfFalse(target) = instruction.op {
            if let Some(slot) = targets.get_mut(target) {
                *slot = true;
            }
        }
    }
    let mut owned: Vec<Option<bool>> =
        vec![None; function.local_count.max(function.parameters.len())];
    // The instruction that pushed each value on the stack, where it is known.
    let mut producers: Vec<Option<usize>> = Vec::new();
    for ip in 0..count {
        let Some(depth) = depths[ip] else {
            producers.clear();
            continue;
        };
        if targets[ip] || producers.len() != depth {
            producers = vec![None; depth];
        }
        let op = &function.code[ip].op;
        let Some((pops, pushes)) = stack_effect(op) else {
            producers.clear();
            continue;
        };
        if matches!(op, Op::Add) && depth >= 2 {
            let fresh = |producer: Option<usize>| {
                producer.is_some_and(|producer| {
                    matches!(function.code[producer].op, Op::NumberToText | Op::Add)
                })
            };
            let left = producers[depth - 2];
            plan[ip] = u8::from(fresh(left)) | (u8::from(fresh(producers[depth - 1])) << 1);
            let appended = match (
                left.map(|producer| &function.code[producer].op),
                function.code.get(ip + 1).map(|next| &next.op),
            ) {
                (Some(Op::Load(source)), Some(Op::Store(target)))
                    if source == target && !targets.get(ip + 1).copied().unwrap_or(true) =>
                {
                    Some(*target)
                }
                // `return s + piece`: the interpreter lets go of the local first and appends
                // in place too.
                (Some(Op::Load(source)), Some(Op::Return))
                    if !targets.get(ip + 1).copied().unwrap_or(true) =>
                {
                    Some(*source)
                }
                _ => None,
            };
            if let Some(slot) = appended {
                let in_place = match owned.get(slot).copied().flatten() {
                    Some(known) => known,
                    None => {
                        let known = text_local_owned(function, &depths, &targets, slot).is_ok();
                        if let Some(entry) = owned.get_mut(slot) {
                            *entry = Some(known);
                        }
                        known
                    }
                };
                if in_place {
                    plan[ip] |= 4;
                }
            }
        }
        producers.truncate(depth.saturating_sub(pops));
        producers.extend(std::iter::repeat_n(Some(ip), pushes));
    }
    plan
}

/// The instruction that consumes the value the `Load` at `ip` leaves on the stack, and which of
/// its operands that value is (0 is the first it pops, the deepest). The scan follows
/// straight-line code; a branch or a join before the consumer is reported as not provable.
fn load_consumer(
    function: &Function,
    depths: &[Option<usize>],
    targets: &[bool],
    ip: usize,
) -> Result<(usize, usize), usize> {
    let position = depths.get(ip).copied().flatten().ok_or(ip)?;
    let mut at = ip + 1;
    loop {
        let instruction = function.code.get(at).ok_or(at)?;
        if targets.get(at).copied().unwrap_or(true) {
            return Err(at);
        }
        let before = depths.get(at).copied().flatten().ok_or(at)?;
        let (pops, _) = stack_effect(&instruction.op).ok_or(at)?;
        let floor = before.checked_sub(pops).ok_or(at)?;
        if floor > position {
            if matches!(
                instruction.op,
                Op::Jump(_) | Op::JumpIfFalse(_) | Op::Return
            ) {
                return Err(at);
            }
            at += 1;
            continue;
        }
        return Ok((at, position - floor));
    }
}

/// Whether the text local `slot` holds text no one else holds, at every append to it, because
/// of how the function is written, so that appending in place (and charging only the appended
/// bytes, when the text has room) agrees with the interpreter, which counts the holders of the
/// text as it runs:
///
/// - the local is not a parameter, and every store into it is of text made right there (a
///   constant, a concatenation, a number written as text), at an instruction no jump lands on;
/// - every load of it is consumed by an operation that reads the text and keeps nothing of it:
///   its length, a comparison, `print`, `text_find`, a concatenation (which makes new text), or
///   `return`.
///
/// `Err` holds the first instruction that breaks this. Copying the text into another local,
/// passing it to a call, storing it in a list or record or capturing it all end up here, and
/// those functions stay in the interpreter.
pub(crate) fn text_local_owned(
    function: &Function,
    depths: &[Option<usize>],
    targets: &[bool],
    slot: usize,
) -> Result<(), usize> {
    if slot < function.parameters.len() {
        return Err(0);
    }
    for (ip, instruction) in function.code.iter().enumerate() {
        match &instruction.op {
            Op::Store(target) if *target == slot => {
                let made_here = ip > 0
                    && !targets[ip]
                    && matches!(
                        &function.code[ip - 1].op,
                        Op::Const(Value::Text(_)) | Op::Add | Op::NumberToText
                    );
                if !made_here {
                    return Err(ip);
                }
            }
            Op::Load(source) if *source == slot => {
                let (consumer, _) = load_consumer(function, depths, targets, ip)?;
                let reads = matches!(
                    function.code[consumer].op,
                    Op::Length
                        | Op::Equal
                        | Op::NotEqual
                        | Op::Less
                        | Op::LessEqual
                        | Op::Greater
                        | Op::GreaterEqual
                        | Op::Print
                        | Op::AssertValues
                        | Op::PrintErr
                        | Op::TextFind
                        | Op::Add
                        | Op::Return
                );
                if !reads {
                    return Err(consumer);
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// Which functions can reach themselves through calls: a direct call, or a call through a
/// function value, which reaches the functions a function value is made from whose value type is
/// the called value's type (`function_value_call_targets`). Every function on a cycle of the call
/// graph is recursive (Tarjan's strongly connected components).
fn recursive_functions(functions: &[Function]) -> Vec<bool> {
    let values = function_value_signatures(functions);
    let edges: Vec<Vec<usize>> = functions
        .iter()
        .map(|function| {
            let mut targets: Vec<usize> = Vec::new();
            for (ip, instruction) in function.code.iter().enumerate() {
                match &instruction.op {
                    Op::Call(target, _) => targets.push(*target),
                    Op::CallFn(argc) => targets.extend(function_value_call_targets(
                        function, functions, &values, ip, *argc,
                    )),
                    _ => {}
                }
            }
            targets.retain(|target| *target < functions.len());
            targets.sort_unstable();
            targets.dedup();
            targets
        })
        .collect();
    let count = functions.len();
    let mut recursive = vec![false; count];
    let mut index_of = vec![usize::MAX; count];
    let mut low = vec![0_usize; count];
    let mut on_stack = vec![false; count];
    let mut stack: Vec<usize> = Vec::new();
    let mut next_index = 0_usize;
    // Iterative, so that a deep call graph does not overflow the compiler's own stack: each frame
    // is a node and how many of its edges have been looked at.
    for root in 0..count {
        if index_of[root] != usize::MAX {
            continue;
        }
        let mut frames: Vec<(usize, usize)> = vec![(root, 0)];
        index_of[root] = next_index;
        low[root] = next_index;
        next_index += 1;
        stack.push(root);
        on_stack[root] = true;
        while let Some(&mut (node, ref mut edge)) = frames.last_mut() {
            if let Some(&target) = edges[node].get(*edge) {
                *edge += 1;
                if index_of[target] == usize::MAX {
                    index_of[target] = next_index;
                    low[target] = next_index;
                    next_index += 1;
                    stack.push(target);
                    on_stack[target] = true;
                    frames.push((target, 0));
                } else if on_stack[target] {
                    low[node] = low[node].min(index_of[target]);
                }
                continue;
            }
            frames.pop();
            if let Some(&(parent, _)) = frames.last() {
                low[parent] = low[parent].min(low[node]);
            }
            if low[node] == index_of[node] {
                let mut members = Vec::new();
                while let Some(member) = stack.pop() {
                    on_stack[member] = false;
                    members.push(member);
                    if member == node {
                        break;
                    }
                }
                let cycle = members.len() > 1 || edges[node].contains(&node);
                if cycle {
                    for member in members {
                        recursive[member] = true;
                    }
                }
            }
        }
    }
    recursive
}

/// Every function a function value is made from (`MakeFn`, `MakeClosure`), with the type of the
/// value made: its parameters after the captured ones, and its result.
fn function_value_signatures(functions: &[Function]) -> Vec<(usize, Type)> {
    let mut values: Vec<(usize, Type)> = functions
        .iter()
        .flat_map(|function| function.code.iter())
        .filter_map(|instruction| {
            let (target, captured) = match &instruction.op {
                Op::MakeFn(target) => (*target, 0),
                Op::MakeClosure(target, captured) => (*target, *captured),
                _ => return None,
            };
            let made = functions.get(target)?;
            let parameters = made.parameters.get(captured..)?.to_vec();
            Some((target, Type::Fn(parameters, Box::new(made.result.clone()))))
        })
        .collect();
    values.sort_by_key(|(target, _)| *target);
    values.dedup();
    values
}

/// The functions the call through a function value at `ip` (`CallFn(argc)`) can reach: those a
/// function value of the called value's type is made from. The type is read where the value was
/// made, from a parameter's type or from a call's result, through locals; when it cannot be told,
/// every function value of `argc` parameters is a target.
fn function_value_call_targets(
    function: &Function,
    functions: &[Function],
    values: &[(usize, Type)],
    ip: usize,
    argc: usize,
) -> Vec<usize> {
    let called = ListFlow::new(function, functions).and_then(|flow| {
        let producer = operand_producer(&flow, ip, 0)?;
        function_value_type(&flow, producer, &mut Vec::new())
    });
    values
        .iter()
        .filter(|(_, ty)| match &called {
            Some(called) => ty == called,
            None => matches!(ty, Type::Fn(parameters, _) if parameters.len() == argc),
        })
        .map(|(target, _)| *target)
        .collect()
}

/// The type of the function value the instruction at `producer` leaves, when it can be told.
fn function_value_type(
    flow: &ListFlow<'_>,
    producer: usize,
    assumed: &mut Vec<usize>,
) -> Option<Type> {
    let function = flow.function;
    let fn_type = |ty: &Type| matches!(ty, Type::Fn(_, _)).then(|| ty.clone());
    match &function.code.get(producer)?.op {
        Op::MakeFn(target) => {
            let made = flow.functions.get(*target)?;
            Some(Type::Fn(
                made.parameters.clone(),
                Box::new(made.result.clone()),
            ))
        }
        Op::MakeClosure(target, captured) => {
            let made = flow.functions.get(*target)?;
            Some(Type::Fn(
                made.parameters.get(*captured..)?.to_vec(),
                Box::new(made.result.clone()),
            ))
        }
        Op::Call(target, _) => fn_type(&flow.functions.get(*target)?.result),
        Op::Load(slot) if *slot < function.parameters.len() => fn_type(&function.parameters[*slot]),
        Op::Load(slot) => {
            if assumed.contains(slot) {
                return None;
            }
            assumed.push(*slot);
            // Every value a local holds has the local's type: the first store whose value's
            // type can be told gives it.
            function
                .code
                .iter()
                .enumerate()
                .filter(|(_, instruction)| matches!(instruction.op, Op::Store(stored) if stored == *slot))
                .find_map(|(store, _)| {
                    let value = operand_producer(flow, store, 0)?;
                    function_value_type(flow, value, assumed)
                })
        }
        _ => None,
    }
}

/// A function that returns one of its own text parameters with a piece appended
/// (`return s + piece`), which the VM can do in place when the caller gives up its copy.
fn is_text_appender(function: &Function) -> bool {
    function.code.windows(4).any(|window| {
        matches!(
            (&window[0].op, &window[1].op, &window[2].op, &window[3].op),
            (Op::Load(slot), Op::Load(_) | Op::Const(_), Op::Add, Op::Return)
                if function.parameters.get(*slot) == Some(&Type::Text)
        )
    })
}

/// What `list_local_is_exclusive` and its helpers need to know about one function.
struct ListFlow<'a> {
    function: &'a Function,
    functions: &'a [Function],
    depths: Rc<Vec<Option<usize>>>,
    /// Whether some jump lands on each instruction.
    jump_targets: Rc<Vec<bool>>,
    /// Stores that copy one list local into another where nothing can update either list after
    /// the copy (see `list_alias_stores`).
    alias_stores: Rc<Vec<bool>>,
}

/// The questions the call-graph analyses ask of a function (`ListFlow` alias stores, whether a
/// callee only reads a list parameter, whether its results are fresh, ...). Each is asked of a
/// function and can lead back to itself through the calls it makes, so every one runs inside
/// `analysed`.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Query {
    Flow,
    ParameterReadOnly(usize),
    ReturnsBlocker(bool),
    FreshLists,
    ListExclusive(usize, bool),
    ReadOrReturned(usize),
    KeepsNothing(usize),
    OwnerTrackedCallee,
    FreshArrays,
    FreshArrayLists,
    ArrayReturnsOrParameters,
    ArrayExclusive(usize),
    ArrayParameterReadOrReturned(usize),
}

#[derive(Clone, Copy)]
enum Answer {
    Flag(bool),
    Blocker(Option<usize>),
    Exclusive(Result<(), usize>),
}

#[derive(Default)]
struct Analysis {
    /// The questions being answered, outermost first.
    active: Vec<(Query, usize)>,
    /// The lowest position in `active` that a question met again while it was open (the answer
    /// then assumed that question's own answer was the cautious one), within the question
    /// being answered now.
    lowest_hit: Option<usize>,
    /// Finished answers that did not lean on an open question, kept until the outermost
    /// question is answered (the functions are the same for as long as it takes).
    memo: std::collections::HashMap<(Query, usize), Answer>,
    aliases: std::collections::HashMap<usize, Rc<Vec<bool>>>,
    /// How many `KeptAnalyses` there are. While there is one, answers and facts are kept.
    kept: usize,
    /// The stack depths and jump targets of a function, `None` where it has none to give.
    shapes: std::collections::HashMap<usize, Option<Shape>>,
    /// What was found for each local of a function.
    locals: std::collections::HashMap<(LocalFact, usize), Vec<bool>>,
    /// The types before each instruction of a function, or where inference stopped.
    types: std::collections::HashMap<usize, InferredTypes>,
    /// For a program, by where its functions are: `loop_safepoint_status`, and
    /// `native_arena_allocation_sites_with` without and with lists.
    safepoints: std::collections::HashMap<usize, Rc<Vec<LoopSafepoints>>>,
    sites: std::collections::HashMap<(usize, bool), Rc<Vec<Vec<bool>>>>,
}

type InferredTypes = (Option<Rc<NativeTypeStates>>, Option<usize>);

/// The stack depth at each instruction, and whether some jump lands on it: `None` where one goes
/// past the end, which code nothing reaches may do.
type Shape = (Rc<Vec<Option<usize>>>, Option<Rc<Vec<bool>>>);

/// The facts about every local of a function that several passes ask for.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum LocalFact {
    Followed,
    RowLists,
    CountedSet,
    CountedPush,
}

/// Keeps the answers of these analyses, and the facts about each function they start from, while
/// one compilation runs: several passes ask the same of each function, some for each of its
/// instructions. The functions must not change or move while it lives, since they are told
/// apart by where they are.
pub(crate) struct KeptAnalyses(());

impl KeptAnalyses {
    pub(crate) fn new() -> Self {
        ANALYSIS.with(|analysis| analysis.borrow_mut().kept += 1);
        Self(())
    }
}

impl Drop for KeptAnalyses {
    fn drop(&mut self) {
        ANALYSIS.with(|analysis| {
            let mut analysis = analysis.borrow_mut();
            analysis.kept -= 1;
            if analysis.kept == 0 {
                *analysis = Analysis::default();
            }
        });
    }
}

/// Whether what is worked out now may be kept: not inside a question, whose answer may lean on
/// one that is still open.
fn keeps_analyses() -> bool {
    ANALYSIS.with(|analysis| {
        let analysis = analysis.borrow();
        analysis.kept > 0 && analysis.active.is_empty()
    })
}

/// `compute`, once for each function while analyses are kept.
fn local_fact(
    fact: LocalFact,
    function: &Function,
    compute: impl FnOnce() -> Vec<bool>,
) -> Vec<bool> {
    let key = (fact, std::ptr::from_ref(function) as usize);
    let keeps = keeps_analyses();
    if let Some(known) = ANALYSIS.with(|analysis| analysis.borrow().locals.get(&key).cloned()) {
        return known;
    }
    let found = compute();
    if keeps {
        ANALYSIS.with(|analysis| analysis.borrow_mut().locals.insert(key, found.clone()));
    }
    found
}

/// The stack depths and jump targets of `function`, worked out once while analyses are kept.
fn shape(function: &Function) -> Option<Shape> {
    let key = std::ptr::from_ref(function) as usize;
    if let Some(known) = ANALYSIS.with(|analysis| analysis.borrow().shapes.get(&key).cloned()) {
        return known;
    }
    let found = (|| {
        let depths = compute_stack_depths(function)?;
        let mut targets = vec![false; function.code.len()];
        let inside = function.code.iter().all(|instruction| {
            let (Op::Jump(target) | Op::JumpIfFalse(target)) = instruction.op else {
                return true;
            };
            targets
                .get_mut(target)
                .map(|landed_on| *landed_on = true)
                .is_some()
        });
        Some((Rc::new(depths), inside.then(|| Rc::new(targets))))
    })();
    ANALYSIS.with(|analysis| {
        let mut analysis = analysis.borrow_mut();
        if analysis.kept > 0 {
            analysis.shapes.insert(key, found.clone());
        }
    });
    found
}

/// The stack depth at each instruction something reaches.
fn stack_depths(function: &Function) -> Option<Vec<Option<usize>>> {
    shape(function).map(|(depths, _)| depths.to_vec())
}

thread_local! {
    static ANALYSIS: std::cell::RefCell<Analysis> = std::cell::RefCell::new(Analysis::default());
}

/// What `enter` found.
enum Entry {
    /// The answer is known (finished before, or the question is open and the cautious answer
    /// stands in for it).
    Known,
    /// The question is open now; `depth` is its place in `active` and `saved` the hit mark of
    /// the question that asked it.
    Open { depth: usize, saved: Option<usize> },
}

fn analysis_key(function: &Function, query: Query) -> (Query, usize) {
    (query, function as *const Function as usize)
}

/// Opens the question `query` of `function`, or says it is already answered or open. A question
/// that is open when it is asked again is a cycle in the calls: the caller gets the cautious
/// answer, and the questions between hold answers that lean on it, which are not kept.
fn enter(key: (Query, usize), known: impl FnOnce(&Analysis) -> bool) -> Entry {
    ANALYSIS.with(|analysis| {
        let mut analysis = analysis.borrow_mut();
        if known(&analysis) {
            return Entry::Known;
        }
        if let Some(position) = analysis.active.iter().position(|open| *open == key) {
            analysis.lowest_hit = Some(
                analysis
                    .lowest_hit
                    .map_or(position, |low| low.min(position)),
            );
            return Entry::Known;
        }
        let depth = analysis.active.len();
        analysis.active.push(key);
        let saved = analysis.lowest_hit.take();
        Entry::Open { depth, saved }
    })
}

/// Closes the question opened at `depth`. Returns whether its answer may be kept: it leaned on
/// no question open above it (it may have met itself).
fn leave(depth: usize, saved: Option<usize>) -> bool {
    ANALYSIS.with(|analysis| {
        let mut analysis = analysis.borrow_mut();
        analysis.active.pop();
        let own = analysis.lowest_hit.take();
        let independent = own.is_none_or(|low| low >= depth);
        analysis.lowest_hit = match (saved, own.filter(|low| *low < depth)) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        independent
    })
}

fn finish_outermost() {
    ANALYSIS.with(|analysis| {
        let mut analysis = analysis.borrow_mut();
        if analysis.active.is_empty() {
            if analysis.kept == 0 {
                analysis.memo.clear();
                analysis.aliases.clear();
            }
            analysis.lowest_hit = None;
        }
    });
}

/// Runs `compute` as the question `query` of `function`: once for the whole of one outermost
/// question, never inside itself (it answers `cut` there), and with the answer kept only when it
/// does not lean on a question still open. Without that, a function that calls itself (or two
/// that call each other) asked the same question without end, and a chain of functions that each
/// call the next twice asked it exponentially often.
fn analysed(
    query: Query,
    function: &Function,
    cut: Answer,
    compute: impl FnOnce() -> Answer,
) -> Answer {
    let key = analysis_key(function, query);
    let mut remembered = None;
    let entry = enter(key, |analysis| {
        remembered = analysis.memo.get(&key).copied();
        remembered.is_some()
    });
    match entry {
        Entry::Known => remembered.unwrap_or(cut),
        Entry::Open { depth, saved } => {
            let answer = compute();
            if leave(depth, saved) {
                ANALYSIS.with(|analysis| analysis.borrow_mut().memo.insert(key, answer));
            }
            finish_outermost();
            answer
        }
    }
}

fn analysed_flag(query: Query, function: &Function, compute: impl FnOnce() -> bool) -> bool {
    match analysed(query, function, Answer::Flag(false), || {
        Answer::Flag(compute())
    }) {
        Answer::Flag(flag) => flag,
        _ => false,
    }
}

fn analysed_blocker(
    query: Query,
    function: &Function,
    compute: impl FnOnce() -> Option<usize>,
) -> Option<usize> {
    match analysed(query, function, Answer::Blocker(Some(0)), || {
        Answer::Blocker(compute())
    }) {
        Answer::Blocker(blocker) => blocker,
        _ => Some(0),
    }
}

fn analysed_exclusive(
    query: Query,
    function: &Function,
    compute: impl FnOnce() -> Result<(), usize>,
) -> Result<(), usize> {
    match analysed(query, function, Answer::Exclusive(Err(0)), || {
        Answer::Exclusive(compute())
    }) {
        Answer::Exclusive(found) => found,
        _ => Err(0),
    }
}

/// Marks the answer being computed as one that must not be kept (it was cut short for a reason
/// other than a repeated question).
fn analysis_cut_short() {
    ANALYSIS.with(|analysis| analysis.borrow_mut().lowest_hit = Some(0));
}

/// Whether the question is open now (and records that the answer being computed leans on it).
fn analysis_is_open(function: &Function, query: Query) -> bool {
    let key = analysis_key(function, query);
    ANALYSIS.with(|analysis| {
        let mut analysis = analysis.borrow_mut();
        match analysis.active.iter().position(|open| *open == key) {
            Some(position) => {
                analysis.lowest_hit = Some(
                    analysis
                        .lowest_hit
                        .map_or(position, |low| low.min(position)),
                );
                true
            }
            None => false,
        }
    })
}

impl<'a> ListFlow<'a> {
    fn new(function: &'a Function, functions: &'a [Function]) -> Option<Self> {
        if too_large_for_native(function) {
            return None;
        }
        let (depths, jump_targets) = shape(function)?;
        let jump_targets = jump_targets?;
        let mut flow = Self {
            function,
            functions,
            depths,
            jump_targets,
            alias_stores: Rc::new(vec![false; function.code.len()]),
        };
        // Finding the harmless copies asks whether callees only read a list, which builds the
        // callee's flow, which asks the same of its callees: round a cycle of calls the question
        // comes back to a flow still being built, and that flow trusts no copy (the cautious
        // answer). The answer is kept only when it leaned on no question still open.
        let key = analysis_key(function, Query::Flow);
        let mut remembered = None;
        let entry = enter(key, |analysis| {
            remembered = analysis.aliases.get(&key.1).cloned();
            remembered.is_some()
        });
        match entry {
            Entry::Known => {
                if let Some(aliases) = remembered {
                    flow.alias_stores = aliases;
                }
            }
            Entry::Open { depth, saved } => {
                flow.alias_stores = Rc::new(flow.list_alias_stores());
                if leave(depth, saved) {
                    ANALYSIS.with(|analysis| {
                        analysis
                            .borrow_mut()
                            .aliases
                            .insert(key.1, flow.alias_stores.clone())
                    });
                }
                finish_outermost();
            }
        }
        Some(flow)
    }

    /// Whether code that starts at `start` can reach an in-place update of the list local
    /// `first` or `second` (the two names of one list).
    fn reaches_list_update(&self, start: usize, first: usize, second: usize) -> bool {
        let mut seen = vec![false; self.function.code.len()];
        let mut pending = vec![start];
        while let Some(ip) = pending.pop() {
            let Some(instruction) = self.function.code.get(ip) else {
                continue;
            };
            if std::mem::replace(&mut seen[ip], true) {
                continue;
            }
            if collections::list_update_slot(&instruction.op)
                .is_some_and(|slot| slot == first || slot == second)
            {
                return true;
            }
            match &instruction.op {
                Op::JsonPushLocal(_) => return true,
                Op::Return => {}
                Op::Jump(target) => pending.push(*target),
                Op::JumpIfFalse(target) => {
                    pending.push(*target);
                    pending.push(ip + 1);
                }
                _ => pending.push(ip + 1),
            }
        }
        false
    }

    /// The `Load` / `Store` pairs that give a list a second name (the hidden local of a `for`
    /// loop, or `let ys = xs`) and are harmless because the function updates no list in place
    /// anywhere after the copy, and everything the second name is used for only reads. The two
    /// names then stay the same list for as long as either exists, whoever holds it.
    fn list_alias_stores(&self) -> Vec<bool> {
        let code = &self.function.code;
        let mut candidates: Vec<bool> = (0..code.len())
            .map(|ip| {
                ip > 0
                    && !self.jump_targets[ip]
                    && match (&code[ip - 1].op, &code[ip].op) {
                        (Op::Load(source), Op::Store(target)) => {
                            !self.reaches_list_update(ip + 1, *source, *target)
                        }
                        _ => false,
                    }
            })
            .collect();
        // Keep a copy only while every use of the new name reads; one copy dropped can make
        // another (a copy of that copy) unprovable, so repeat until nothing changes.
        loop {
            let mut changed = false;
            for ip in 0..code.len() {
                if !candidates[ip] {
                    continue;
                }
                let Op::Store(target) = code[ip].op else {
                    continue;
                };
                let reads_only = code.iter().enumerate().all(|(at, instruction)| {
                    !matches!(instruction.op, Op::Load(slot) if slot == target)
                        || self.load_is_read_only(at, &candidates).is_ok()
                });
                if !reads_only {
                    candidates[ip] = false;
                    changed = true;
                }
            }
            if !changed {
                return candidates;
            }
        }
    }

    /// Whether the list the `Load` at `ip` leaves on the stack is consumed by an operation that
    /// only reads it. The scan follows straight-line code; a branch or a join before the
    /// consumer is reported as not provable.
    fn load_is_read_only(&self, ip: usize, aliases: &[bool]) -> Result<(), usize> {
        let position = self.depths.get(ip).copied().flatten().ok_or(ip)?;
        let mut at = ip + 1;
        loop {
            let instruction = self.function.code.get(at).ok_or(at)?;
            if self.jump_targets[at] {
                return Err(at);
            }
            let before = self.depths.get(at).copied().flatten().ok_or(at)?;
            let (pops, _) = stack_effect(&instruction.op).ok_or(at)?;
            if before.checked_sub(pops).ok_or(at)? > position {
                // Does not touch the list: carry on.
                if matches!(
                    instruction.op,
                    Op::Jump(_) | Op::JumpIfFalse(_) | Op::Return
                ) {
                    return Err(at);
                }
                at += 1;
                continue;
            }
            return match &instruction.op {
                // `text_join` and `bytes_join` read the items and keep nothing of the list, and
                // an array kernel (`array_f64`, a shape, the parts of `array_concat`) copies
                // what it reads.
                Op::Length
                | Op::Index
                | Op::List(_)
                | Op::Equal
                | Op::NotEqual
                | Op::TextJoin
                | Op::BytesJoin
                | Op::BytesFromInts
                | Op::AssertValues
                | Op::Array(_, _) => Ok(()),
                // `set_of(xs)` reads the items, and `let ys = list_insert(xs, i, v)` copies a
                // list something holds.
                Op::Collection(function)
                    if *function == guion_model::CollectionFunction::SetFromList
                        || (collections::makes_fresh_list(*function)
                            && before.checked_sub(function.arity()) == Some(position)) =>
                {
                    Ok(())
                }
                op if native_host_op_code(op).is_some() => Ok(()),
                Op::Store(_) if aliases.get(at).copied().unwrap_or(false) => Ok(()),
                Op::Call(target, argc) => {
                    let argument = position + argc - before;
                    // A callee whose question about this parameter is open is a cycle of calls.
                    if self.functions.get(*target).is_none_or(|callee| {
                        analysis_is_open(callee, Query::ParameterReadOnly(argument))
                    }) || !self.functions.get(*target).is_some_and(|callee| {
                        callee.parameters.len() == *argc
                            && (list_parameter_is_read_only(callee, self.functions, argument)
                                || (list_parameter_keeps_nothing(callee, self.functions, argument)
                                    && (callee.parameters[argument] != callee.result
                                        || list_returns_blocker(callee, self.functions, true)
                                            .is_none())))
                    }) {
                        return Err(at);
                    }
                    Ok(())
                }
                _ => Err(at),
            };
        }
    }
}

/// Whether a list pushed to or updated in place by `local` stays the only holder of its buffer
/// for the whole function, so that appending in place and charging as the interpreter does for a
/// list with one owner agree. The interpreter counts holders as it runs; machine code cannot, so
/// it accepts only functions where the count is one at every append because of how the function
/// is written:
///
/// - the local is not a parameter, and every store into it is a list made right there (`[]` of a
///   known item type or a literal with items), at an instruction no jump lands on;
/// - every load of it is consumed by an operation that reads the list and keeps no reference to
///   it: its length, an index, a list-toolkit function, a higher-order operation, a comparison,
///   a call whose callee only reads that parameter (never storing it, passing it on to anything
///   that keeps it, or updating it), or a copy into another local after which nothing in the
///   function updates a list in place.
///
/// `Err` holds the first instruction that breaks this, for the report of why a function is not in
/// machine code. Aliasing that can be followed by an update (`let ys = xs` and then a push),
/// passing the list to a call that may keep it, storing it in a record or list, capturing it in a
/// closure and returning it all end up here, and those functions stay in the interpreter, where
/// the holder count is exact.
/// `list_local_is_exclusive` (see above), where `allow_return` also accepts a load that is returned (the
/// function then hands its only holder to the caller).
fn list_local_is_exclusive(
    flow: &ListFlow<'_>,
    local: usize,
    allow_return: bool,
) -> Result<(), usize> {
    analysed_exclusive(
        Query::ListExclusive(local, allow_return),
        flow.function,
        || list_local_is_exclusive_unchecked(flow, local, allow_return),
    )
}

fn list_local_is_exclusive_unchecked(
    flow: &ListFlow<'_>,
    local: usize,
    allow_return: bool,
) -> Result<(), usize> {
    if local < flow.function.parameters.len() {
        return Err(0);
    }
    for (ip, instruction) in flow.function.code.iter().enumerate() {
        match &instruction.op {
            Op::Store(slot) if *slot == local => {
                let made_here = ip > 0
                    && !flow.jump_targets[ip]
                    && match &flow.function.code[ip - 1].op {
                        Op::MakeTypedList(item) => {
                            matches!(
                                item,
                                Type::Int
                                    | Type::Float64
                                    | Type::Bool
                                    | Type::Text
                                    | Type::Bytes
                                    | Type::Array(_)
                                    | Type::Map(_)
                                    | Type::Record(_)
                            ) || native_row_type(item)
                        }
                        // A literal of floats is packed storage; an empty one is not the same
                        // value as `[]` of floats, and the types of its items are not known here.
                        Op::MakeList(count) => *count > 0,
                        // A constant list is not marked owned: the first update copies it.
                        Op::Constant(_) => true,
                        // The list `array_to_list` and `array_shape` make.
                        Op::Array(_, _) => true,
                        // A slice, a range, the values of a map: a new list each time.
                        Op::List(_) => true,
                        Op::Collection(function) => collections::makes_fresh_list(*function),
                        // A list a function made and returned is held by no one else.
                        Op::Call(target, _) => {
                            function_returns_fresh_lists(flow.functions, *target)
                        }
                        _ => false,
                    };
                if !made_here {
                    return Err(ip);
                }
            }
            Op::Load(slot) if *slot == local => {
                let returned = allow_return
                    && !flow.jump_targets.get(ip + 1).copied().unwrap_or(true)
                    && matches!(
                        flow.function.code.get(ip + 1).map(|next| &next.op),
                        Some(Op::Return)
                    );
                if !returned && !(allow_return && returned_inside_a_value(flow, ip)) {
                    if let Err(blocker) = flow.load_is_read_only(ip, &flow.alias_stores) {
                        if !captured_by_a_held_closure(flow, ip, local)
                            && !collections::row_joins_a_list(flow, ip, local)
                        {
                            return Err(blocker);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// Whether what the load at `ip` leaves is returned inside a record, `Option` or `Result` made
/// of it right there (`return Found(items, true)`, `return Ok(Found(items, n))`): from the load
/// to the `Return` there is nothing but loads, constants, arithmetic, comparisons, field reads
/// and those constructors, no jump lands among them, and the `Return` hands back the one value they made. The function's names for
/// the list end with the call, as they do for `return items`, so the value is its only holder.
fn returned_inside_a_value(flow: &ListFlow<'_>, ip: usize) -> bool {
    let code = &flow.function.code;
    let mut at = ip + 1;
    loop {
        if flow.jump_targets.get(at).copied().unwrap_or(true) {
            return false;
        }
        match code.get(at).map(|next| &next.op) {
            Some(Op::Return) => return at > ip + 1 && flow.depths.get(at) == Some(&Some(1)),
            Some(
                Op::Load(_)
                | Op::Const(_)
                | Op::Constant(_)
                | Op::MakeRecord(_, _)
                | Op::MakeOk
                | Op::MakeErr
                | Op::MakeSome
                // What works out the value's other fields keeps nothing.
                | Op::Less
                | Op::LessEqual
                | Op::Greater
                | Op::GreaterEqual
                | Op::Equal
                | Op::NotEqual
                | Op::Add
                | Op::Subtract
                | Op::Multiply
                | Op::Not
                | Op::Negate
                | Op::Length
                | Op::GetField(_, _),
            ) => at += 1,
            _ => return false,
        }
    }
}

/// Whether the load at `ip` of the list local `local` is captured by a closure that a local then
/// holds for as long as the list could be updated: the closure is stored straight into a local
/// that only ever holds closures capturing this list and is only called (or handed to a
/// higher-order operation, which keeps nothing). The interpreter then finds the closure as one
/// more holder of the list until the local is next assigned, and copies it at the first update;
/// machine code marks the list when the closure is made (`mark_copy_on_write`) and copies it at
/// that update too, charging the same. The closure holds its own copy of the items, so the
/// update cannot change what it sees.
fn captured_by_a_held_closure(flow: &ListFlow<'_>, ip: usize, local: usize) -> bool {
    let function = flow.function;
    let capture_of = |load: usize| -> Option<usize> {
        let (consumer, _) = load_consumer(function, &flow.depths, &flow.jump_targets, load).ok()?;
        matches!(function.code[consumer].op, Op::MakeClosure(_, _)).then_some(consumer)
    };
    let Some(made) = capture_of(ip) else {
        return false;
    };
    let Some(Op::Store(holder)) = function.code.get(made + 1).map(|next| &next.op) else {
        return false;
    };
    let holder = *holder;
    if holder < function.parameters.len()
        || holder == local
        || flow.jump_targets.get(made + 1).copied().unwrap_or(true)
    {
        return false;
    }
    let captures: Vec<usize> = function
        .code
        .iter()
        .enumerate()
        .filter(|(_, instruction)| matches!(instruction.op, Op::Load(slot) if slot == local))
        .filter_map(|(load, _)| capture_of(load))
        .collect();
    function
        .code
        .iter()
        .enumerate()
        .all(|(at, instruction)| match &instruction.op {
            Op::Store(slot) if *slot == holder => {
                at > 0 && !flow.jump_targets[at] && captures.contains(&(at - 1))
            }
            Op::Load(slot) if *slot == holder => {
                // The function value is the last operand of the call that makes it.
                match load_consumer(function, &flow.depths, &flow.jump_targets, at) {
                    Ok((consumer, operand)) => match &function.code[consumer].op {
                        Op::CallFn(argc) => operand == *argc,
                        op => native_host_op_code(op).is_some(),
                    },
                    Err(_) => false,
                }
            }
            _ => true,
        })
}

/// Whether every list `functions[index]` returns is made by the function and held by nothing
/// else: a list literal, the result of `map_list`, `filter_list` or a sort, the result of a call
/// to such a function, or a local that holds only lists made that way and is not shared. A list
/// that is a parameter, an alias, a field or the result of a toolkit function is not known to be
/// fresh, and a function that returns one is left to the interpreter, which counts holders.
fn function_returns_fresh_lists(functions: &[Function], index: usize) -> bool {
    let Some(function) = functions.get(index) else {
        return false;
    };
    if !matches!(&function.result, Type::List(item)
        if matches!(**item, Type::Int | Type::Float64 | Type::Bool | Type::Text | Type::Array(_) | Type::Record(_))
            || native_row_type(item))
    {
        return false;
    }
    analysed_flag(Query::FreshLists, function, || {
        list_returns_blocker(function, functions, true).is_none()
    })
}

/// The first `Return` of a list-returning function whose list is not known to be fresh.
///
/// `fresh_only` asks whether every list is fresh (what a caller needs to know to append to the
/// result in place). Without it, a function may also hand back a list parameter (or a captured
/// list, which arrives as one) that it only reads: the holders are the caller's, so the callers
/// are the ones that must not append to the result, and `function_returns_fresh_lists` says so.
fn list_returns_blocker(
    function: &Function,
    functions: &[Function],
    fresh_only: bool,
) -> Option<usize> {
    if !matches!(function.result, Type::List(_)) {
        return None;
    }
    analysed_blocker(Query::ReturnsBlocker(fresh_only), function, || {
        list_returns_blocker_unchecked(function, functions, fresh_only)
    })
}

fn list_returns_blocker_unchecked(
    function: &Function,
    functions: &[Function],
    fresh_only: bool,
) -> Option<usize> {
    let Some(flow) = ListFlow::new(function, functions) else {
        return Some(0);
    };
    for (ip, instruction) in function.code.iter().enumerate() {
        if !matches!(instruction.op, Op::Return) {
            continue;
        }
        let fresh = ip > 0
            && !flow.jump_targets[ip]
            && match &function.code[ip - 1].op {
                Op::MakeTypedList(_) | Op::MakeList(_) | Op::Array(_, _) => true,
                Op::Collection(function) => collections::makes_fresh_list(*function),
                // Not marked owned, so whoever updates it copies it.
                Op::Constant(_) => true,
                // The list an update hands back has one holder: the interpreter updates in
                // place only a list nothing else holds, and copies any other.
                Op::ListPush | Op::ListSet => true,
                Op::HigherOrder(
                    HigherOrderKind::MapList
                    | HigherOrderKind::FilterList
                    | HigherOrderKind::SortBy
                    | HigherOrderKind::SortByKey
                    | HigherOrderKind::SortByIntKey
                    | HigherOrderKind::MergeSortedByIntKey,
                )
                | Op::SortBy(_)
                | Op::SortByKey(_)
                | Op::SortByIntKey(_)
                | Op::MergeSortedByIntKey(_)
                | Op::SortNatural => true,
                Op::Call(target, _) => {
                    function_returns_fresh_lists(functions, *target)
                        || (!fresh_only
                            && functions.get(*target).is_some_and(|callee| {
                                list_returns_blocker(callee, functions, false).is_none()
                            }))
                }
                Op::Load(slot) if *slot < function.parameters.len() => {
                    !fresh_only
                        && function.parameters[*slot] == function.result
                        && !function.code.iter().any(|other| {
                            matches!(&other.op, Op::Store(stored) if stored == slot)
                                || collections::list_update_slot(&other.op) == Some(*slot)
                        })
                }
                Op::Load(slot) => {
                    list_local_is_exclusive(&flow, *slot, true).is_ok()
                        || followed_list_locals(function, functions).get(*slot) == Some(&true)
                }
                _ => false,
            };
        if !fresh {
            return Some(ip);
        }
    }
    None
}

/// Whether `callee` only reads its list parameter number `parameter`.
fn list_parameter_is_read_only(
    callee: &Function,
    functions: &[Function],
    parameter: usize,
) -> bool {
    analysed_flag(Query::ParameterReadOnly(parameter), callee, || {
        list_parameter_is_read_only_unchecked(callee, functions, parameter)
    })
}

fn list_parameter_is_read_only_unchecked(
    callee: &Function,
    functions: &[Function],
    parameter: usize,
) -> bool {
    let Some(flow) = ListFlow::new(callee, functions) else {
        return false;
    };
    callee
        .code
        .iter()
        .enumerate()
        .all(|(ip, instruction)| match &instruction.op {
            Op::Store(slot) if *slot == parameter => false,
            op if collections::list_update_slot(op) == Some(parameter) => false,
            Op::Load(slot) if *slot == parameter => {
                flow.load_is_read_only(ip, &flow.alias_stores).is_ok()
            }
            _ => true,
        })
}

/// The reason a function that pushes to a list local cannot run in machine code, if any: the
/// instruction where ownership of the list stops being provable.
fn list_push_ownership_blocker(function: &Function, functions: &[Function]) -> Option<usize> {
    let pushed: Vec<(usize, usize)> = function
        .code
        .iter()
        .enumerate()
        .filter_map(|(ip, instruction)| {
            collections::list_growth_slot(&instruction.op).map(|slot| (ip, slot))
        })
        .collect();
    let (first_push, _) = *pushed.first()?;
    // Who holds a row taken out of a list of rows is found when it is taken.
    let taken = collections::taken_row_locals(function);
    let row_lists = collections::row_list_locals(function, functions);
    let Some(flow) = ListFlow::new(function, functions) else {
        return Some(first_push);
    };
    for (ip, local) in pushed {
        if taken.get(local).copied().unwrap_or(false)
            || row_lists.get(local).copied().unwrap_or(false)
        {
            continue;
        }
        if let Err(blocker) = list_local_is_exclusive(&flow, local, true) {
            if !counted_list_push_local(function, functions, local)
                && followed_list_locals(function, functions).get(local) != Some(&true)
            {
                return Some(if blocker == 0 { ip } else { blocker });
            }
        }
    }
    None
}

/// Whether the list local `slot` holds a list only it holds wherever it is pushed to
/// (`list_local_is_exclusive`), so a push appends in place with no look at who holds it.
pub(crate) fn list_local_is_exclusive_in(
    function: &Function,
    functions: &[Function],
    slot: usize,
) -> bool {
    analysed_exclusive(Query::ListExclusive(slot, true), function, || {
        ListFlow::new(function, functions).map_or(Err(0), |flow| {
            list_local_is_exclusive_unchecked(&flow, slot, true)
        })
    })
    .is_ok()
}

/// The items of a list whose push and whose `set xs[i] = v` machine code decides at run time
/// from the list's `owned` mark (`counted_list_push_local`, `counted_list_set_local`): the
/// mark is kept for these lists wherever something else comes to hold one.
pub(crate) fn counted_list_item(item: &Type) -> bool {
    matches!(item, Type::Int | Type::Bool | Type::Float64 | Type::Text)
}

/// Whether `set xs[i] = v` on the list local `slot` (`Op::ListSetLocal`) is decided at run time
/// as a counted push is (`counted_list_push_local`): the local is not proven to hold its list
/// alone, and no other way of telling who holds it applies. Only where the update could not be
/// made in place without a look: the local is also pushed to, or it is a copy of another name
/// (`var ys = xs`) that is not proven to stay the same list.
pub(crate) fn counted_list_set_local(
    function: &Function,
    functions: &[Function],
    slot: usize,
) -> bool {
    // Asked for every `set xs[i] = v` of a function: answered once for each local that has one.
    local_fact(LocalFact::CountedSet, function, || {
        let mut updated = vec![false; function.local_count];
        for instruction in &function.code {
            if let Op::ListSetLocal(slot) = instruction.op {
                if let Some(entry) = updated.get_mut(slot) {
                    *entry = true;
                }
            }
        }
        updated
            .into_iter()
            .enumerate()
            .map(|(slot, updated)| {
                updated && find_counted_list_set_local(function, functions, slot)
            })
            .collect()
    })
    .get(slot)
    .copied()
    .unwrap_or(false)
}

fn find_counted_list_set_local(function: &Function, functions: &[Function], slot: usize) -> bool {
    let needs_a_look = || {
        let Some(flow) = ListFlow::new(function, functions) else {
            return false;
        };
        function.code.iter().enumerate().any(|(ip, instruction)| {
            collections::list_growth_slot(&instruction.op) == Some(slot)
                || (matches!(instruction.op, Op::Store(stored) if stored == slot)
                    && ip > 0
                    && matches!(function.code[ip - 1].op, Op::Load(_))
                    && !flow.alias_stores.get(ip).copied().unwrap_or(false))
                // A record or map literal took the list.
                || (matches!(instruction.op, Op::Load(loaded) if loaded == slot)
                    && result_consumer(&flow, ip).is_some_and(|(consumer, _)| {
                        matches!(function.code[consumer].op, Op::MakeRecord(_, _) | Op::MakeMap(_))
                    }))
        })
    };
    slot >= function.parameters.len()
        && needs_a_look()
        && !list_local_is_exclusive_in(function, functions, slot)
        && followed_list_locals(function, functions).get(slot) != Some(&true)
        && !collections::taken_row_locals(function)
            .get(slot)
            .copied()
            .unwrap_or(false)
        && !collections::row_list_locals(function, functions)
            .get(slot)
            .copied()
            .unwrap_or(false)
        && counted_list_push_local(function, functions, slot)
}

/// Whether a push to the list local `slot` (`set xs = list_push(xs, v)`, `Op::ListPushLocal`)
/// that is not proven to hold its list alone can be decided at run time as the interpreter
/// decides it: every list the local holds is one the function follows (`OwnerTracking`, with
/// such pushes as updates that keep following it), so the list's `owned` mark and a comparison
/// with the function's other names of the list (its locals, which keep holding a list until a
/// store replaces it, as the interpreter's slots do, and what is on the stack) tell whether the
/// interpreter would find a second holder. That needs every handle a local holds to stay the
/// handle of its list for the whole call: a function whose loops retire dead handles at a
/// safepoint (where a dead local's list may be let go of and its handle given to a new list)
/// is not decided this way.
pub(crate) fn counted_list_push_local(
    function: &Function,
    functions: &[Function],
    slot: usize,
) -> bool {
    // Asked for every update of a function: answered once for each local that has one.
    local_fact(LocalFact::CountedPush, function, || {
        // Only a local that is updated, or is a copy of another name, in a function that
        // updates some list.
        let mut updated = vec![false; function.local_count];
        let mut updates = false;
        for (ip, instruction) in function.code.iter().enumerate() {
            let slot = match instruction.op {
                Op::Store(slot) if ip > 0 && matches!(function.code[ip - 1].op, Op::Load(_)) => {
                    Some(slot)
                }
                ref op => {
                    let slot = collections::list_update_slot(op);
                    updates |= slot.is_some();
                    slot
                }
            };
            if let Some(entry) = slot.and_then(|slot| updated.get_mut(slot)) {
                *entry = true;
            }
        }
        if !updates {
            updated.fill(false);
        }
        updated
            .into_iter()
            .enumerate()
            .map(|(slot, updated)| {
                updated && find_counted_list_push_local(function, functions, slot)
            })
            .collect()
    })
    .get(slot)
    .copied()
    .unwrap_or(false)
}

fn find_counted_list_push_local(function: &Function, functions: &[Function], slot: usize) -> bool {
    let Some(flow) = ListFlow::new(function, functions) else {
        return false;
    };
    // A copy a push makes is a new list the arena keeps until the call returns: inside a loop
    // that would keep one per turn, where the interpreter lets go of each.
    let in_a_loop = function.code.iter().enumerate().any(|(at, instruction)| {
        matches!(instruction.op, Op::Jump(target) | Op::JumpIfFalse(target)
            if target <= at
                && function.code[target..=at]
                    .iter()
                    .any(|inner| collections::list_update_slot(&inner.op) == Some(slot)))
    });
    let tracking = OwnerTracking {
        flow,
        counted_pushes: true,
        own_lists: false,
    };
    !in_a_loop && !function_loops_may_allocate(function) && tracking.local(slot, &mut Vec::new())
}

/// The list locals of a function that updates in place a list another of its locals may hold too
/// (`for x in xs` gives the list a second name, as `let ys = xs` does): those that hold only
/// lists the function makes, every name of which it can compare where it makes an update, as the
/// interpreter counts the holders there. Empty where no update needs that. A safepoint leaves
/// lists of numbers where they are and stores any other again under one new handle for all of its
/// names (`is_followed_list`).
pub(crate) fn followed_list_locals(function: &Function, functions: &[Function]) -> Vec<bool> {
    local_fact(LocalFact::Followed, function, || {
        find_followed_list_locals(function, functions)
    })
}

fn find_followed_list_locals(function: &Function, functions: &[Function]) -> Vec<bool> {
    let taken = collections::taken_row_locals(function);
    let row_lists = collections::row_list_locals(function, functions);
    let updated: Vec<usize> = function
        .code
        .iter()
        .filter_map(|instruction| match &instruction.op {
            Op::CollectionLocal(guion_model::CollectionFunction::TakeItem, _) => None,
            op => collections::list_update_slot(op),
        })
        .filter(|slot| {
            *slot >= function.parameters.len()
                && !taken.get(*slot).copied().unwrap_or(true)
                && !row_lists.get(*slot).copied().unwrap_or(true)
        })
        .collect();
    if updated.is_empty() {
        return Vec::new();
    }
    let Some(flow) = ListFlow::new(function, functions) else {
        return Vec::new();
    };
    let shared: Vec<usize> = updated
        .into_iter()
        .filter(|slot| list_local_is_exclusive(&flow, *slot, true).is_err())
        .collect();
    if shared.is_empty() {
        return Vec::new();
    }
    let tracking = OwnerTracking {
        flow,
        counted_pushes: true,
        own_lists: true,
    };
    let followed: Vec<bool> = (0..function.local_count)
        .map(|slot| slot >= function.parameters.len() && tracking.local(slot, &mut Vec::new()))
        .collect();
    if shared.iter().any(|slot| followed[*slot]) {
        followed
    } else {
        Vec::new()
    }
}

/// Whether some loop of `function` makes a call or an operation that may leave a new arena
/// handle, so that a safepoint there may store lists again under new handles or retire a dead
/// local's list. Conservative: anything but plain arithmetic, locals, jumps and list reads.
fn function_loops_may_allocate(function: &Function) -> bool {
    function.code.iter().enumerate().any(|(ip, instruction)| {
        let target = match instruction.op {
            Op::Jump(target) | Op::JumpIfFalse(target) if target <= ip => target,
            _ => return false,
        };
        function.code[target..=ip].iter().any(|inner| {
            !matches!(
                inner.op,
                Op::Const(_)
                    | Op::Constant(_)
                    | Op::Load(_)
                    | Op::Store(_)
                    | Op::Pop
                    | Op::Add
                    | Op::Subtract
                    | Op::Multiply
                    | Op::Divide
                    | Op::Remainder
                    | Op::IntegerDivide
                    | Op::Equal
                    | Op::NotEqual
                    | Op::Less
                    | Op::LessEqual
                    | Op::Greater
                    | Op::GreaterEqual
                    | Op::Not
                    | Op::Length
                    | Op::Index
                    | Op::Jump(_)
                    | Op::JumpIfFalse(_)
                    | Op::ListPushLocal(_)
                    | Op::CollectionLocal(
                        guion_model::CollectionFunction::ListInsert
                            | guion_model::CollectionFunction::ListRemove,
                        _
                    )
            )
        })
    })
}

/// The instruction that pushed the value `from_top` places below the top of the stack when
/// `ip` starts (0 is the top), found along straight-line code: `None` where a jump lands
/// between the two or the value was not pushed by one instruction.
fn operand_producer(flow: &ListFlow<'_>, ip: usize, from_top: usize) -> Option<usize> {
    let before = flow.depths.get(ip).copied().flatten()?;
    let position = before.checked_sub(from_top.checked_add(1)?)?;
    let mut at = ip;
    loop {
        if *flow.jump_targets.get(at)? {
            return None;
        }
        at = at.checked_sub(1)?;
        let op = &flow.function.code.get(at)?.op;
        if matches!(op, Op::Jump(_) | Op::JumpIfFalse(_) | Op::Return) {
            return None;
        }
        let depth = flow.depths.get(at).copied().flatten()?;
        let (pops, pushes) = stack_effect(op)?;
        let floor = depth.checked_sub(pops)?;
        if floor <= position {
            return (pushes == 1 && floor == position).then_some(at);
        }
    }
}

/// The consumer of the value the instruction at `ip` pushed (its only result), found along
/// straight-line code, and the operand it is (0 is the deepest of what the consumer pops).
fn result_consumer(flow: &ListFlow<'_>, ip: usize) -> Option<(usize, usize)> {
    let before = flow.depths.get(ip).copied().flatten()?;
    let (pops, pushes) = stack_effect(&flow.function.code.get(ip)?.op)?;
    if pushes != 1 {
        return None;
    }
    let position = before.checked_sub(pops)?;
    let mut at = ip + 1;
    loop {
        let instruction = flow.function.code.get(at)?;
        if *flow.jump_targets.get(at)? {
            return None;
        }
        let depth = flow.depths.get(at).copied().flatten()?;
        let (pops, _) = stack_effect(&instruction.op)?;
        let floor = depth.checked_sub(pops)?;
        if floor > position {
            if matches!(
                instruction.op,
                Op::Jump(_) | Op::JumpIfFalse(_) | Op::Return
            ) {
                return None;
            }
            at += 1;
            continue;
        }
        return Some((at, position - floor));
    }
}

/// Whether `callee` does nothing with its list parameter `parameter` but read it and hand it
/// straight back (`return xs`): after the call nothing holds the list but what held it before,
/// and the call's result.
fn list_parameter_read_or_returned(
    callee: &Function,
    functions: &[Function],
    parameter: usize,
) -> bool {
    analysed_flag(Query::ReadOrReturned(parameter), callee, || {
        list_parameter_read_or_returned_unchecked(callee, functions, parameter)
    })
}

fn list_parameter_read_or_returned_unchecked(
    callee: &Function,
    functions: &[Function],
    parameter: usize,
) -> bool {
    let Some(flow) = ListFlow::new(callee, functions) else {
        return false;
    };
    callee
        .code
        .iter()
        .enumerate()
        .all(|(ip, instruction)| match &instruction.op {
            Op::Store(slot) if *slot == parameter => false,
            op if collections::list_update_slot(op) == Some(parameter) => false,
            Op::Load(slot) if *slot == parameter => {
                let returned = !flow.jump_targets.get(ip + 1).copied().unwrap_or(true)
                    && matches!(
                        callee.code.get(ip + 1).map(|next| &next.op),
                        Some(Op::Return)
                    );
                returned || flow.load_is_read_only(ip, &flow.alias_stores).is_ok()
            }
            _ => true,
        })
}

thread_local! {
    /// How many callees `list_parameter_keeps_nothing` is looking into at once.
    static PARAMETER_FOLLOW_DEPTH: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Whether `callee` keeps nothing of its list parameter `parameter` beyond what it returns: it
/// reads it, updates it (an update the caller's `owned` mark decides, so a list the caller still
/// holds is copied, as the interpreter copies a list with a second holder), hands it to calls
/// that keep nothing of it, and returns it or what an update made of it. After such a call the
/// caller's list has the holders it had before, plus the result when the result is the list (a
/// callee that returns only lists it made or updated, `list_returns_blocker` with `fresh_only`,
/// hands back a copy, never the caller's list). Calls nested past a few levels are not looked
/// into.
fn list_parameter_keeps_nothing(
    callee: &Function,
    functions: &[Function],
    parameter: usize,
) -> bool {
    const MAX_DEPTH: usize = 4;
    if PARAMETER_FOLLOW_DEPTH.with(std::cell::Cell::get) >= MAX_DEPTH {
        // Cut short by depth, which the answers above must not keep.
        analysis_cut_short();
        return false;
    }
    analysed_flag(Query::KeepsNothing(parameter), callee, || {
        let Some(flow) = ListFlow::new(callee, functions) else {
            return false;
        };
        PARAMETER_FOLLOW_DEPTH.with(|depth| depth.set(depth.get() + 1));
        let keeps_nothing = OwnerTracking {
            flow,
            counted_pushes: false,
            own_lists: false,
        }
        .local(parameter, &mut Vec::new());
        PARAMETER_FOLLOW_DEPTH.with(|depth| depth.set(depth.get() - 1));
        keeps_nothing
    })
}

/// The kind `native_list_push_value` is told for a list of records or `Bytes` it always copies
/// (`copied_handle_push`).
pub(crate) const NATIVE_LIST_COPIED_HANDLE_KIND: i64 = 64;

/// Whether the `list_push(xs, v)` at `ip` always copies its list in the interpreter: `xs` is
/// read from a local, which still holds it, and the update is not what the function returns
/// (where the interpreter would let go of the local first).
pub(crate) fn push_always_copies(function: &Function, functions: &[Function], ip: usize) -> bool {
    matches!(function.code[ip].op, Op::ListPush)
        && !matches!(
            function.code.get(ip + 1).map(|next| &next.op),
            Some(Op::Return)
        )
        && update_operand_is_loaded(function, functions, ip)
}

/// The items of a list `list_push` copies as handles where the push always copies
/// (`push_always_copies`): `Bytes`, and records that are not blocks of words.
pub(crate) fn copied_handle_item(item: &Type, records: &[guion_model::RecordDefinition]) -> bool {
    match item {
        Type::Bytes => true,
        Type::Record(name) => records
            .iter()
            .find(|record| record.name == *name)
            .is_some_and(|record| !native_record_has_native_layout(record, records)),
        _ => false,
    }
}

/// The item types `list_push` and `list_set` that hand back a list run with in machine code.
fn owner_tracked_item(item: &Type, set: bool) -> bool {
    matches!(item, Type::Int | Type::Float64 | Type::Bool) || (!set && *item == Type::Text)
}

/// Where machine code can tell at run time whether the interpreter would find the list an update
/// takes (`list_push(xs, v)` or `list_set(xs, i, v)`, the forms that hand back a list) held once.
///
/// The interpreter updates a list in place when its value is the only holder (for `return
/// list_push(..)` after letting go of the function's locals that hold it) and copies it
/// otherwise. Machine code decides the same way with what it knows at run time: whether a local
/// of the function or another value on its stack holds the same list, and the list's `owned`
/// mark, which says nothing outside the function holds it (set when the interpreter hands the
/// function a list nothing else holds, when the list is made, and by a machine-code caller that
/// does not hold it itself). That mark is only exact for a list whose every name in the function
/// is followed: a parameter, a list made here, a list an update or a call that hands back one of
/// its arguments or a fresh list made, and locals that hold only such lists and pass them only to
/// operations that keep nothing of them. This is that test.
struct OwnerTracking<'a> {
    flow: ListFlow<'a>,
    /// Whether a push to a local in place (`Op::ListPushLocal`) keeps the local followed: true
    /// where every such push is decided at run time (`counted_list_push_local`) or proven to
    /// hold its list alone.
    counted_pushes: bool,
    /// Whether every update in place of a local keeps it followed, and only lists the function
    /// makes itself are (see `followed_list_locals`).
    own_lists: bool,
}

impl<'a> OwnerTracking<'a> {
    /// Whether the value the instruction at `producer` leaves is a list the function follows.
    fn source(&self, producer: usize, assumed: &mut Vec<usize>) -> bool {
        let function = self.flow.function;
        match &function.code[producer].op {
            Op::MakeList(_) | Op::MakeTypedList(_) | Op::Constant(_) => true,
            Op::Load(slot) if self.own_lists && *slot < function.parameters.len() => false,
            Op::Load(slot) => self.local(*slot, assumed),
            Op::List(_) | Op::Array(_, _) if self.own_lists => true,
            Op::Collection(changed) if self.own_lists => collections::makes_fresh_list(*changed),
            // A row read out of a list of rows, which goes on holding it: whether one still does
            // is found where the row is updated.
            Op::Index if self.own_lists => {
                collections::row_read(&self.flow, producer).is_some_and(|outer| {
                    collections::row_list_locals(function, self.flow.functions).get(outer)
                        == Some(&true)
                })
            }
            // A list read out of a field of a record a parameter the function never replaces
            // holds: machine code reads it as a list not marked owned, and the record keeps
            // holding it, so the interpreter finds a second holder at every push and copies, as
            // machine code does; the copy is the function's own from there.
            Op::GetField(_, _) if self.counted_pushes && !self.own_lists => {
                field_of_a_kept_parameter(&self.flow, producer)
            }
            // A list read out of a map that a local holds unchanged for the whole call: the
            // map keeps holding it, as the record above does.
            Op::Index if self.counted_pushes && !self.own_lists => {
                item_of_a_kept_map(&self.flow, producer)
            }
            Op::ListPush => self.update_site(producer, assumed),
            Op::ListSet => self.update_site(producer, assumed),
            Op::Call(target, argc) => {
                let Some(callee) = self.flow.functions.get(*target) else {
                    return false;
                };
                if !matches!(callee.result, Type::List(_))
                    || callee.parameters.len() != *argc
                    || list_returns_blocker(callee, self.flow.functions, false).is_some()
                {
                    return false;
                }
                // The result may be one of the arguments of its type: those must be followed too.
                (0..*argc).all(|parameter| {
                    callee.parameters[parameter] != callee.result
                        || operand_producer(&self.flow, producer, argc - 1 - parameter)
                            .is_some_and(|argument| self.source(argument, assumed))
                })
            }
            _ => false,
        }
    }

    /// Whether the update at `ip` takes a list the function follows (see the type).
    fn update_site(&self, ip: usize, assumed: &mut Vec<usize>) -> bool {
        let from_top = match self.flow.function.code[ip].op {
            Op::ListPush => 1,
            Op::ListSet => 2,
            _ => return false,
        };
        operand_producer(&self.flow, ip, from_top)
            .is_some_and(|producer| self.source(producer, assumed))
    }

    /// Whether the value the instruction at `producer` leaves goes only where nothing keeps it:
    /// an operation that only reads it, a followed local, the list operand of an update, a
    /// return, or a call that only reads it or hands it back (whose result must then go only
    /// to such places too).
    fn use_keeps_nothing(&self, producer: usize, assumed: &mut Vec<usize>) -> bool {
        let function = self.flow.function;
        if matches!(function.code[producer].op, Op::Load(_))
            && self
                .flow
                .load_is_read_only(producer, &self.flow.alias_stores)
                .is_ok()
        {
            return true;
        }
        let Some((consumer, operand)) = result_consumer(&self.flow, producer) else {
            return false;
        };
        match &function.code[consumer].op {
            Op::Return | Op::Pop => true,
            Op::Print if self.own_lists => true,
            Op::Store(slot) => self.local(*slot, assumed),
            // A record or map literal that a local then holds unchanged for the whole call:
            // machine code marks the list as held where the literal is made, and every later
            // update copies it first, as the interpreter does.
            Op::MakeRecord(_, _) | Op::MakeMap(_) if self.counted_pushes && !self.own_lists => {
                held_by_a_kept_literal(&self.flow, consumer)
            }
            Op::ListPush | Op::ListSet => operand == 0,
            // A list of rows holds it from then on, as one a row was read out of does.
            op if self.own_lists && collections::joins_rows(op, operand) => {
                collections::tracks_rows(function, self.flow.functions)
            }
            Op::Call(target, argc) => self.flow.functions.get(*target).is_some_and(|callee| {
                callee.parameters.len() == *argc
                    && (list_parameter_read_or_returned(callee, self.flow.functions, operand)
                        || list_parameter_keeps_nothing(callee, self.flow.functions, operand))
                    && (callee.parameters[operand] != callee.result
                        || self.use_keeps_nothing(consumer, assumed))
            }),
            op => native_host_op_code(op).is_some(),
        }
    }

    /// Whether every list the local `slot` holds is one the function follows and every use of it
    /// keeps nothing of the list.
    fn local(&self, slot: usize, assumed: &mut Vec<usize>) -> bool {
        if assumed.contains(&slot) {
            return true;
        }
        assumed.push(slot);
        let function = self.flow.function;
        function
            .code
            .iter()
            .enumerate()
            .all(|(ip, instruction)| match &instruction.op {
                Op::Store(stored) if *stored == slot => operand_producer(&self.flow, ip, 0)
                    .is_some_and(|producer| self.source(producer, assumed)),
                op if collections::list_growth_slot(op) == Some(slot) => self.counted_pushes,
                op if collections::list_update_slot(op) == Some(slot) => {
                    (self.own_lists || self.counted_pushes) && matches!(op, Op::ListSetLocal(_))
                }
                Op::Load(loaded) if *loaded == slot => self.use_keeps_nothing(ip, assumed),
                _ => true,
            })
    }
}

/// Whether the `list_push` or `list_set` at `ip` that hands back a list can be decided in
/// machine code as the interpreter decides it (see `OwnerTracking`).
fn owner_tracked_update(function: &Function, functions: &[Function], ip: usize) -> bool {
    let Some(flow) = ListFlow::new(function, functions) else {
        return false;
    };
    let tracking = OwnerTracking {
        flow,
        counted_pushes: false,
        own_lists: false,
    };
    let mut assumed = Vec::new();
    if !tracking.update_site(ip, &mut assumed) {
        return false;
    }
    // Where the update returns, the interpreter lets go of the locals first: nothing but the list
    // and its operands may be on the stack.
    let operands = if matches!(function.code[ip].op, Op::ListPush) {
        2
    } else {
        3
    };
    !matches!(
        function.code.get(ip + 1).map(|next| &next.op),
        Some(Op::Return)
    ) || tracking.flow.depths.get(ip).copied().flatten() == Some(operands)
}

/// Whether every update in `callee` of a list it may have been handed is one machine code
/// decides at run time (`owner_tracked_update`), and it calls nothing it hands a list.
fn owner_tracked_callee(callee: &Function, functions: &[Function]) -> bool {
    analysed_flag(Query::OwnerTrackedCallee, callee, || {
        owner_tracked_callee_unchecked(callee, functions)
    })
}

fn owner_tracked_callee_unchecked(callee: &Function, functions: &[Function]) -> bool {
    let mut tracked_update = false;
    for (ip, instruction) in callee.code.iter().enumerate() {
        match instruction.op {
            Op::ListPush | Op::ListSet => {
                if !owner_tracked_update(callee, functions, ip) {
                    return false;
                }
                tracked_update = true;
            }
            Op::MapSet | Op::ListPushLocal(_) | Op::ListSetLocal(_) | Op::CollectionLocal(_, _) => {
                return false
            }
            _ => {}
        }
    }
    tracked_update
}

/// Whether the list local `slot` is one `OwnerTracking` follows: a copy of another name of a
/// followed list (`var ys = xs`) then needs no proof that the two never diverge, as machine code
/// counts the names at run time where an update is made.
fn owner_tracked_local(function: &Function, functions: &[Function], slot: usize) -> bool {
    let Some(flow) = ListFlow::new(function, functions) else {
        return false;
    };
    let tracking = OwnerTracking {
        flow,
        counted_pushes: false,
        own_lists: false,
    };
    // Only where some update of a list that hands one back reads it.
    function
        .code
        .iter()
        .any(|instruction| matches!(instruction.op, Op::ListPush))
        && tracking.local(slot, &mut Vec::new())
}

/// Whether the list operand of the update at `ip` was loaded from a local: the local still holds
/// it, so the interpreter finds a second holder unless the update is returned.
pub(crate) fn update_operand_is_loaded(
    function: &Function,
    functions: &[Function],
    ip: usize,
) -> bool {
    let from_top = if matches!(function.code[ip].op, Op::ListSet) {
        2
    } else {
        1
    };
    ListFlow::new(function, functions)
        .and_then(|flow| operand_producer(&flow, ip, from_top))
        .is_some_and(|producer| matches!(function.code[producer].op, Op::Load(_)))
}

/// Functions that end with `return map_set(m, ..)`, or call one that does: the interpreter frees
/// the function's own names for `m` before the update, so it is in place exactly when nothing
/// outside holds the map. A caller in machine code tells them which of their map arguments it
/// still holds (`native_lend`), and so does the interpreter when it enters one.
pub(crate) fn map_releasing_functions(functions: &[Function]) -> Vec<bool> {
    let mut releasing: Vec<bool> = functions
        .iter()
        .map(|function| {
            function
                .code
                .windows(2)
                .any(|pair| matches!(pair[0].op, Op::MapSet) && matches!(pair[1].op, Op::Return))
        })
        .collect();
    loop {
        let mut changed = false;
        for (index, function) in functions.iter().enumerate() {
            if !releasing[index]
                && function.code.iter().any(|instruction| {
                    matches!(instruction.op, Op::Call(target, _)
                        if releasing.get(target).copied().unwrap_or(false))
                })
            {
                releasing[index] = true;
                changed = true;
            }
        }
        if !changed {
            return releasing;
        }
    }
}

/// Functions that update a list they did not make, where the interpreter's choice between an
/// update in place and a copy depends on who else holds it (`owner_tracked_update`). A list
/// argument enters them marked as owned when nothing outside holds it.
pub(crate) fn owner_sensitive_functions(functions: &[Function]) -> Vec<bool> {
    let arrays = array_sensitive_functions(functions);
    let values = function_value_targets(functions);
    functions
        .iter()
        .enumerate()
        .zip(arrays)
        .map(|((index, function), arrays)| {
            arrays
                || (!values.contains(&index)
                    && array_release_on_store(function, functions)
                        .into_iter()
                        .any(|release| release))
                || function.code.iter().enumerate().any(|(ip, instruction)| {
                    matches!(instruction.op, Op::ListPush)
                        || (matches!(instruction.op, Op::ListSet)
                            && owner_tracked_update(function, functions, ip))
                })
                // An update of a local decided at run time is charged by the room the
                // interpreter's list has, and marks made on a list here are undone by the caller.
                || counts_local_updates(function, functions)
        })
        .collect()
}

/// Whether some update of a list local of `function` is decided at run time from the list's
/// `owned` mark and the function's other names of it (`counted_list_push_local`,
/// `counted_list_set_local`).
pub(crate) fn counts_local_updates(function: &Function, functions: &[Function]) -> bool {
    function
        .code
        .iter()
        .any(|instruction| match instruction.op {
            Op::ListSetLocal(slot) => counted_list_set_local(function, functions, slot),
            // A push, an insertion or a removal.
            ref op => collections::list_growth_slot(op).is_some_and(|slot| {
                !list_local_is_exclusive_in(function, functions, slot)
                    && followed_list_locals(function, functions).get(slot) != Some(&true)
                    && counted_list_push_local(function, functions, slot)
            }),
        })
}

/// The stores that copy a list local into another that the analysis proved harmless.
fn list_alias_store_set(function: &Function, functions: &[Function]) -> Vec<bool> {
    ListFlow::new(function, functions).map_or_else(
        || vec![false; function.code.len()],
        |flow| flow.alias_stores.to_vec(),
    )
}

/// The operands (by position) an array kernel overwrites in place when the array it was handed
/// has one holder; for every other kernel the holder count does not change what it does or what
/// it charges.
pub(crate) fn array_reuse_operands(function: guion_model::ArrayFunction) -> &'static [usize] {
    use guion_model::ArrayFunction::*;
    match function {
        Set | SetAt | Neg | Abs | Clip | Sqrt | Exp | Log | Log10 | Log2 | Sin | Cos | Tan
        | Asin | Acos | Atan | Sinh | Cosh | Tanh | Floor | Ceil | Round | Pow | AddScalar
        | SubScalar | MulScalar | DivScalar => &[0],
        Add | Sub | Mul | Div | Minimum | Maximum => &[0, 1],
        _ => &[],
    }
}

/// Where the interpreter's value for an array operand came from, as far as the holders go.
#[derive(Clone, Copy, PartialEq)]
enum ArrayHeld {
    /// Made by an array kernel or by a function that returns arrays it made: nothing else holds
    /// it, so the interpreter finds one holder.
    Fresh,
    /// Loaded from a local, which keeps holding it until a store replaces it.
    Local(usize),
    /// Read out of a record, a list, a map, an `Option` or a `Result` that a local holds, which
    /// keeps holding it: the interpreter finds more than one holder.
    Held,
    Other,
}

/// For each `Op::Array` whose kernel may overwrite an operand, which operands (bit `k` for
/// operand `k`) the interpreter hands over with a single holder. The interpreter counts holders
/// as it runs and the kernel updates the buffer in place, charging nothing, exactly when the
/// count is one; machine code keeps arrays behind handles it cannot count, so a function runs
/// there only when this proves the count at every such operand:
///
/// - the result of an array kernel, or of a call to a function that returns arrays it made, has
///   one holder;
/// - an array loaded from a local that is not stored back right after the kernel is also held by
///   that local, so it has more than one;
/// - `set a = array_f(a, ...)` leaves the kernel the only holder of the array `a` held (the
///   interpreter releases the local first) when `a` is exclusive (`array_local_is_exclusive`),
///   and more than one when the same local is also the kernel's other operand;
/// - anything else (a field, an element, a parameter that is stored back, a call that returns
///   an array it did not make) is not provable, and the error is the instruction.
pub(crate) fn array_reuse_plan(
    function: &Function,
    functions: &[Function],
) -> Result<Vec<u8>, usize> {
    let mut plan = vec![0_u8; function.code.len()];
    if !function
        .code
        .iter()
        .any(|instruction| matches!(instruction.op, Op::Array(_, _) | Op::ArraySetLocal(_)))
    {
        return Ok(plan);
    }
    let flow = ListFlow::new(function, functions).ok_or(0_usize)?;
    let tracking = ArrayTracking {
        flow: ListFlow::new(function, functions).ok_or(0_usize)?,
    };
    let mut stack: Vec<ArrayHeld> = Vec::new();
    for (ip, instruction) in function.code.iter().enumerate() {
        let Some(depth) = flow.depths[ip] else {
            stack.clear();
            continue;
        };
        if flow.jump_targets[ip] || stack.len() != depth {
            stack = vec![ArrayHeld::Other; depth];
        }
        let (pops, pushes) = stack_effect(&instruction.op).ok_or(ip)?;
        let at = stack.len().checked_sub(pops).ok_or(ip)?;
        if let Op::ArraySetLocal(slot) = &instruction.op {
            // The interpreter updates the local's array in place when nothing else holds it
            // and charges a whole copy when something does; a local that is exclusive gives a
            // count machine code knows, and one whose array is followed (`ArrayTracking`) is
            // counted at run time.
            match array_local_is_exclusive(&flow, *slot) {
                Ok(()) => plan[ip] |= 1,
                Err(blocker) => {
                    if !tracking.local(*slot, &mut Vec::new()) {
                        return Err(blocker);
                    }
                    plan[ip] |= ARRAY_PLAN_AT_RUN_TIME;
                }
            }
        }
        if let Op::Array(kernel, element) = &instruction.op {
            let (operand_types, _) = kernel.signature(*element);
            for (operand, operand_type) in operand_types.iter().enumerate() {
                let is_array = matches!(
                    operand_type,
                    guion_model::ArrayOperand::AnyArray
                        | guion_model::ArrayOperand::Exact(Type::Array(_))
                );
                if !is_array {
                    continue;
                }
                // Only a kernel that may overwrite the operand needs the count to be exact; for
                // the others the plan only says the operand is the last use of a temporary, so
                // the arena can let go of it at once, as the interpreter does.
                let reuses = array_reuse_operands(*kernel).contains(&operand);
                let single = match stack[at + operand] {
                    ArrayHeld::Fresh => true,
                    ArrayHeld::Local(slot) if reuses => {
                        let stored_back = operand == 0
                            && !flow.jump_targets.get(ip + 1).copied().unwrap_or(true)
                            && matches!(function.code.get(ip + 1).map(|next| &next.op),
                                Some(Op::Store(target)) if *target == slot);
                        let again = stack[at..].iter().enumerate().any(|(other, held)| {
                            other != operand && *held == ArrayHeld::Local(slot)
                        });
                        if stored_back && !again {
                            match array_local_is_exclusive(&flow, slot) {
                                Ok(()) => true,
                                Err(blocker) => {
                                    if !tracking.local(slot, &mut Vec::new()) {
                                        return Err(blocker);
                                    }
                                    plan[ip] |= ARRAY_PLAN_AT_RUN_TIME << operand;
                                    false
                                }
                            }
                        } else {
                            false
                        }
                    }
                    ArrayHeld::Other if reuses => {
                        let from_top = operand_types.len() - 1 - operand;
                        let followed = operand_producer(&tracking.flow, ip, from_top)
                            .is_some_and(|producer| tracking.source(producer, &mut Vec::new()));
                        if !followed {
                            return Err(ip);
                        }
                        plan[ip] |= ARRAY_PLAN_AT_RUN_TIME << operand;
                        false
                    }
                    _ => false,
                };
                if single {
                    plan[ip] |= 1 << operand;
                }
            }
        }
        let inside_a_local = matches!(stack.get(at), Some(ArrayHeld::Local(_) | ArrayHeld::Held));
        stack.truncate(at);
        let pushed = match &instruction.op {
            Op::Array(_, _) => ArrayHeld::Fresh,
            Op::Load(slot) => ArrayHeld::Local(*slot),
            Op::GetField(_, _) | Op::Index | Op::Unwrap | Op::TryResult if inside_a_local => {
                ArrayHeld::Held
            }
            // The list was a temporary that held the array alone, and it is gone.
            Op::Index if item_of_a_fresh_array_list(&flow, ip) => ArrayHeld::Fresh,
            Op::Call(target, _) if function_returns_fresh_arrays(functions, *target) => {
                ArrayHeld::Fresh
            }
            _ => ArrayHeld::Other,
        };
        for _ in 0..pushes {
            stack.push(pushed);
        }
    }
    Ok(plan)
}

/// In a holder plan (`array_reuse_plan`), bit `ARRAY_PLAN_AT_RUN_TIME << k` says the interpreter's
/// holder count of operand `k` (of `array_set` assignment's local for bit 4) is found at run time:
/// machine code counts the function's other names of the array and reads the view's `owned` mark,
/// and hands the arena the answer (`NativeListArena::array_sole_operands`).
pub(crate) const ARRAY_PLAN_AT_RUN_TIME: u8 = 1 << 4;

/// Arrays whose every name in the function is followed, so that whether the interpreter would find
/// one held once can be told at run time: a parameter, a kernel's result, an array a call hands
/// back that is fresh or one of its arguments, and locals that hold only such arrays and hand them
/// only to kernels, to other such locals, back to the caller, or to a call that only reads them or
/// hands them back. A view's `owned` mark then says nothing outside the function holds it, and the
/// function's own names are compared at the update (see `OwnerTracking` for lists).
struct ArrayTracking<'a> {
    flow: ListFlow<'a>,
}

impl ArrayTracking<'_> {
    fn source(&self, producer: usize, assumed: &mut Vec<usize>) -> bool {
        match &self.flow.function.code[producer].op {
            Op::Array(_, _) => true,
            Op::Load(slot) => self.local(*slot, assumed),
            // An array read out of a field of a record a parameter holds (directly or through
            // other fields): the parameter is never replaced, so the record still holds the
            // array at every update and the interpreter finds a second holder. The view machine
            // code reads out of the record is marked as not owned, so the update copies, as the
            // interpreter's does, and the copy it hands back is followed like any kernel result.
            // The same for an array read out of a list (or a field of a record, or an item of a
            // list, through any number of such reads) that a local holds for the whole call.
            Op::GetField(_, _) | Op::Index => self.held_by_a_kept_parameter(producer),
            Op::Call(target, argc) => {
                let Some(callee) = self.flow.functions.get(*target) else {
                    return false;
                };
                matches!(callee.result, Type::Array(_))
                    && callee.parameters.len() == *argc
                    && array_returns_fresh_or_parameters(self.flow.functions, *target)
                    && (0..*argc).all(|parameter| {
                        callee.parameters[parameter] != callee.result
                            || operand_producer(&self.flow, producer, argc - 1 - parameter)
                                .is_some_and(|argument| self.source(argument, assumed))
                    })
            }
            _ => false,
        }
    }

    /// Whether the field read at `producer` reads a record that a parameter the function never
    /// stores to holds, through any number of field reads.
    fn held_by_a_kept_parameter(&self, producer: usize) -> bool {
        field_of_a_kept_parameter(&self.flow, producer)
    }
}

/// Whether the field read at `producer` reads a record that a parameter the function never
/// stores to holds, through any number of field reads: that record holds the field's value for
/// the whole call.
fn field_of_a_kept_parameter(flow: &ListFlow<'_>, producer: usize) -> bool {
    let function = flow.function;
    let mut at = producer;
    loop {
        // A field read takes the record; an item read takes the list under the index.
        let from_top = match &function.code[at].op {
            Op::GetField(_, _) => 0,
            Op::Index => 1,
            _ => return false,
        };
        let Some(container) = operand_producer(flow, at, from_top) else {
            return false;
        };
        match &function.code[container].op {
            Op::GetField(_, _) | Op::Index => at = container,
            Op::Load(slot) => return local_kept_for_the_call(flow, *slot),
            _ => return false,
        }
    }
}

/// The first `set xs[i] = v` on a list local that follows a record literal whose record can hold
/// a list of the local's type.
fn record_holds_updated_list(
    function: &Function,
    records: &[guion_model::RecordDefinition],
    locals_at_ip: &[Option<Rc<Vec<Option<Type>>>>],
) -> Option<usize> {
    let first_update = function
        .code
        .iter()
        .position(|instruction| matches!(instruction.op, Op::ListSetLocal(_)))?;
    let made: Vec<Type> = function.code[..first_update]
        .iter()
        .filter_map(|instruction| match instruction.op {
            Op::MakeRecord(record, _) if collections::record_may_hold_a_list(record, records) => {
                Some(match records.get(record) {
                    Some(record) => Type::Record(record.name.to_string()),
                    None => Type::Unit,
                })
            }
            _ => None,
        })
        .collect();
    if made.is_empty() {
        return None;
    }
    function
        .code
        .iter()
        .enumerate()
        .find_map(|(ip, instruction)| {
            let Op::ListSetLocal(slot) = instruction.op else {
                return None;
            };
            let list = locals_at_ip
                .get(ip)
                .and_then(Option::as_ref)
                .and_then(|locals| locals.get(slot))
                .and_then(Option::as_ref);
            let held = match list {
                Some(list) => made.iter().any(|record| {
                    *record == Type::Unit || may_contain_value(record, list, records)
                }),
                // Never reached, so never run.
                None => locals_at_ip.get(ip).is_some_and(Option::is_some),
            };
            held.then_some(first_update)
        })
}

/// Whether an instruction updates the local `slot` in place.
fn updates_local_in_place(op: &Op, slot: usize) -> bool {
    matches!(op, Op::ListPushLocal(updated)
        | Op::ListSetLocal(updated)
        | Op::JsonPushLocal(updated)
        | Op::JsonSetLocal(updated)
        | Op::ArraySetLocal(updated)
        | Op::CollectionLocal(_, updated) if *updated == slot)
}

/// Whether the local `slot` is set once, outside every loop, and never updated in place.
fn local_kept_unchanged(flow: &ListFlow<'_>, slot: usize) -> bool {
    local_kept_for_the_call(flow, slot)
        && !flow
            .function
            .code
            .iter()
            .any(|instruction| updates_local_in_place(&instruction.op, slot))
}

/// Whether the record or map literal at `literal` is stored right there in a local that holds
/// it unchanged for the whole call (`let b = Bag(1, xs)`, `let m = {"a": xs}`): what the
/// literal holds is then held at every later point of the call.
fn held_by_a_kept_literal(flow: &ListFlow<'_>, literal: usize) -> bool {
    let function = flow.function;
    if flow.jump_targets.get(literal + 1).copied().unwrap_or(true) {
        return false;
    }
    matches!(function.code.get(literal + 1).map(|next| &next.op),
        Some(Op::Store(holder))
            if *holder >= function.parameters.len() && local_kept_unchanged(flow, *holder))
}

/// Whether the item read at `producer` reads a map that a local holds unchanged for the whole
/// call: a map parameter the function never stores to, or a local set once to a map literal.
fn item_of_a_kept_map(flow: &ListFlow<'_>, producer: usize) -> bool {
    let function = flow.function;
    let Some(container) = operand_producer(flow, producer, 1) else {
        return false;
    };
    let Op::Load(slot) = function.code[container].op else {
        return false;
    };
    let is_map = if slot < function.parameters.len() {
        matches!(function.parameters[slot], Type::Map(_))
    } else {
        function.code.windows(2).any(|pair| {
            matches!(pair[0].op, Op::MakeMap(_) | Op::MakeTypedMap(_))
                && matches!(pair[1].op, Op::Store(stored) if stored == slot)
        })
    };
    is_map && local_kept_unchanged(flow, slot)
}

/// Whether the local `slot` holds one value from where it is first set until the call returns:
/// a parameter the function never stores to, or a local stored once, outside every loop, and
/// never updated in place but by appending (which keeps every item it held). What it holds is
/// then held at every later point of the call.
fn local_kept_for_the_call(flow: &ListFlow<'_>, slot: usize) -> bool {
    let function = flow.function;
    let updated = function.code.iter().any(|instruction| {
        matches!(instruction.op, Op::ListSetLocal(stored)
            | Op::ArraySetLocal(stored)
            | Op::JsonSetLocal(stored) if stored == slot)
    });
    if updated {
        return false;
    }
    let stores: Vec<usize> = function
        .code
        .iter()
        .enumerate()
        .filter(|(_, instruction)| matches!(instruction.op, Op::Store(stored) if stored == slot))
        .map(|(ip, _)| ip)
        .collect();
    if slot < function.parameters.len() {
        return stores.is_empty();
    }
    let [store] = stores[..] else {
        return false;
    };
    !function.code.iter().enumerate().any(|(ip, instruction)| {
        matches!(instruction.op, Op::Jump(target) | Op::JumpIfFalse(target)
            if target <= store && store <= ip)
    })
}

impl ArrayTracking<'_> {
    fn use_keeps_nothing(&self, producer: usize, assumed: &mut Vec<usize>) -> bool {
        let Some((consumer, operand)) = result_consumer(&self.flow, producer) else {
            return false;
        };
        match &self.flow.function.code[consumer].op {
            Op::Array(_, _) | Op::Return | Op::Pop => true,
            Op::Store(slot) => self.local(*slot, assumed),
            Op::Call(target, argc) => self.flow.functions.get(*target).is_some_and(|callee| {
                callee.parameters.len() == *argc
                    && array_parameter_read_or_returned(callee, self.flow.functions, operand)
                    && (callee.parameters[operand] != callee.result
                        || self.use_keeps_nothing(consumer, assumed))
            }),
            _ => false,
        }
    }

    fn local(&self, slot: usize, assumed: &mut Vec<usize>) -> bool {
        if assumed.contains(&slot) {
            return true;
        }
        assumed.push(slot);
        self.flow
            .function
            .code
            .iter()
            .enumerate()
            .all(|(ip, instruction)| match &instruction.op {
                Op::Store(stored) if *stored == slot => operand_producer(&self.flow, ip, 0)
                    .is_some_and(|producer| self.source(producer, assumed)),
                Op::Load(loaded) if *loaded == slot => self.use_keeps_nothing(ip, assumed),
                _ => true,
            })
    }
}

/// Whether `callee` only hands its array parameter `parameter` to kernels or straight back.
fn array_parameter_read_or_returned(
    callee: &Function,
    functions: &[Function],
    parameter: usize,
) -> bool {
    analysed_flag(
        Query::ArrayParameterReadOrReturned(parameter),
        callee,
        || array_parameter_read_or_returned_unchecked(callee, functions, parameter),
    )
}

fn array_parameter_read_or_returned_unchecked(
    callee: &Function,
    functions: &[Function],
    parameter: usize,
) -> bool {
    let Some(flow) = ListFlow::new(callee, functions) else {
        return false;
    };
    callee
        .code
        .iter()
        .enumerate()
        .all(|(ip, instruction)| match &instruction.op {
            Op::Store(slot) | Op::ArraySetLocal(slot) if *slot == parameter => false,
            Op::Load(slot) if *slot == parameter => {
                (!flow.jump_targets.get(ip + 1).copied().unwrap_or(true)
                    && matches!(
                        callee.code.get(ip + 1).map(|next| &next.op),
                        Some(Op::Return)
                    ))
                    || matches!(array_load_consumer(&flow, ip), Some(Op::Array(_, _)))
            }
            _ => true,
        })
}

/// Whether every array `functions[index]` returns is fresh (see `function_returns_fresh_arrays`)
/// or one of its parameters, which it only hands to kernels or back.
fn array_returns_fresh_or_parameters(functions: &[Function], index: usize) -> bool {
    let Some(function) = functions.get(index) else {
        return false;
    };
    analysed_flag(Query::ArrayReturnsOrParameters, function, || {
        array_returns_fresh_or_parameters_unchecked(functions, function)
    })
}

fn array_returns_fresh_or_parameters_unchecked(
    functions: &[Function],
    function: &Function,
) -> bool {
    let index = function as *const Function as usize - functions.as_ptr() as usize;
    let index = index / std::mem::size_of::<Function>();
    if function_returns_fresh_arrays(functions, index) {
        return true;
    }
    let Some(flow) = ListFlow::new(function, functions) else {
        return false;
    };
    function.code.iter().enumerate().all(|(ip, instruction)| {
        if !matches!(instruction.op, Op::Return) {
            return true;
        }
        ip > 0
            && !flow.jump_targets[ip]
            && match &function.code[ip - 1].op {
                Op::Array(_, _) => true,
                Op::Call(target, _) => function_returns_fresh_arrays(functions, *target),
                Op::Load(slot) if *slot < function.parameters.len() => {
                    function.parameters[*slot] == function.result
                        && array_parameter_read_or_returned(function, functions, *slot)
                }
                Op::Load(slot) => array_local_is_exclusive(&flow, *slot).is_ok(),
                _ => false,
            }
    })
}

/// Whether argument `argument` of the call at `ip` (one of `argc`) is a list or array this
/// function follows (`OwnerTracking`, `ArrayTracking`): only such an argument may carry its
/// `owned` mark into the call. Anything else (an element read out of a list, a field of a
/// record) may be held by a container the marks do not see.
pub(crate) fn call_argument_followed(
    function: &Function,
    functions: &[Function],
    ip: usize,
    argument: usize,
    argc: usize,
    array: bool,
) -> bool {
    let Some(flow) = ListFlow::new(function, functions) else {
        return false;
    };
    let Some(from_top) = argc.checked_sub(argument + 1) else {
        return false;
    };
    let Some(producer) = operand_producer(&flow, ip, from_top) else {
        return false;
    };
    if array {
        ArrayTracking { flow }.source(producer, &mut Vec::new())
    } else {
        OwnerTracking {
            flow,
            counted_pushes: false,
            own_lists: false,
        }
        .source(producer, &mut Vec::new())
    }
}

/// For each `Store` to an array local whose arrays the function follows (`ArrayTracking`), true:
/// the array the local held before is let go of there when nothing else holds it, as the
/// interpreter frees it.
pub(crate) fn array_release_on_store(function: &Function, functions: &[Function]) -> Vec<bool> {
    let mut release = vec![false; function.code.len()];
    let Some(flow) = ListFlow::new(function, functions) else {
        return release;
    };
    let tracking = ArrayTracking { flow };
    for (ip, instruction) in function.code.iter().enumerate() {
        if let Op::Store(slot) = &instruction.op {
            let array = operand_producer(&tracking.flow, ip, 0).is_some_and(|producer| {
                matches!(function.code[producer].op, Op::Array(_, _))
                    || matches!(&function.code[producer].op, Op::Call(target, _)
                        if functions.get(*target).is_some_and(|callee| matches!(callee.result, Type::Array(_))))
                    || matches!(function.code[producer].op, Op::Load(_))
            });
            release[ip] = array && tracking.local(*slot, &mut Vec::new());
        }
    }
    release
}

/// Functions with an array update whose holder count is found at run time
/// (`ARRAY_PLAN_AT_RUN_TIME`).
pub(crate) fn array_sensitive_functions(functions: &[Function]) -> Vec<bool> {
    functions
        .iter()
        .map(|function| {
            array_reuse_plan(function, functions).is_ok_and(|plan| {
                plan.iter()
                    .any(|bits| bits & (ARRAY_PLAN_AT_RUN_TIME * 0b111) != 0)
            })
        })
        .collect()
}

/// Whether the array local `local` is held by nothing but the local: it is not a parameter,
/// every store into it is the result of an array kernel (or of a function that returns arrays it
/// made) at an instruction no jump lands on, and every load of it is consumed by an array
/// kernel, which keeps no reference, or is returned.
fn array_local_is_exclusive(flow: &ListFlow<'_>, local: usize) -> Result<(), usize> {
    analysed_exclusive(Query::ArrayExclusive(local), flow.function, || {
        array_local_is_exclusive_unchecked(flow, local)
    })
}

fn array_local_is_exclusive_unchecked(flow: &ListFlow<'_>, local: usize) -> Result<(), usize> {
    if local < flow.function.parameters.len() {
        return Err(0);
    }
    for (ip, instruction) in flow.function.code.iter().enumerate() {
        match &instruction.op {
            Op::Store(slot) if *slot == local => {
                let made_here = ip > 0
                    && !flow.jump_targets[ip]
                    && match &flow.function.code[ip - 1].op {
                        Op::Array(_, _) => true,
                        Op::Call(target, _) => {
                            function_returns_fresh_arrays(flow.functions, *target)
                        }
                        Op::Index => item_of_a_fresh_array_list(flow, ip - 1),
                        _ => false,
                    };
                if !made_here {
                    return Err(ip);
                }
            }
            Op::Load(slot) if *slot == local => {
                let returned = !flow.jump_targets.get(ip + 1).copied().unwrap_or(true)
                    && matches!(
                        flow.function.code.get(ip + 1).map(|next| &next.op),
                        Some(Op::Return)
                    );
                if !returned && !matches!(array_load_consumer(flow, ip), Some(Op::Array(_, _))) {
                    return Err(ip);
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// The operation that consumes the value the `Load` at `ip` pushed, found along straight-line
/// code; `None` where a branch or a join comes first.
fn array_load_consumer<'a>(flow: &'a ListFlow<'_>, ip: usize) -> Option<&'a Op> {
    let position = flow.depths.get(ip).copied().flatten()?;
    let mut at = ip + 1;
    loop {
        let instruction = flow.function.code.get(at)?;
        if flow.jump_targets[at] {
            return None;
        }
        let before = flow.depths.get(at).copied().flatten()?;
        let (pops, _) = stack_effect(&instruction.op)?;
        if before.checked_sub(pops)? > position {
            if matches!(
                instruction.op,
                Op::Jump(_) | Op::JumpIfFalse(_) | Op::Return
            ) {
                return None;
            }
            at += 1;
            continue;
        }
        return Some(&instruction.op);
    }
}

/// Whether the item read at `ip` reads an array out of a temporary list that held it alone
/// (`make_rows()[0]`): the list is the result of a call to a function that returns list literals
/// of arrays it made (`function_returns_fresh_array_lists`), and the read is its only use, so
/// the interpreter lets go of the list there and finds the array held once.
fn item_of_a_fresh_array_list(flow: &ListFlow<'_>, ip: usize) -> bool {
    matches!(flow.function.code[ip].op, Op::Index)
        && operand_producer(flow, ip, 1).is_some_and(|container| {
            matches!(flow.function.code[container].op, Op::Call(target, _)
                if function_returns_fresh_array_lists(flow.functions, target))
        })
}

/// For each instruction, whether it reads an array out of a temporary list that held it alone
/// (`item_of_a_fresh_array_list`).
pub(crate) fn fresh_array_list_reads(function: &Function, functions: &[Function]) -> Vec<bool> {
    let reads = function
        .code
        .iter()
        .any(|instruction| matches!(instruction.op, Op::Index));
    match ListFlow::new(function, functions).filter(|_| reads) {
        Some(flow) => (0..function.code.len())
            .map(|ip| item_of_a_fresh_array_list(&flow, ip))
            .collect(),
        None => vec![false; function.code.len()],
    }
}

/// Whether every list `functions[index]` returns is a list literal of arrays the function made,
/// each the result of an array kernel or of a call to a function that returns arrays it made:
/// the list holds each array alone, and nothing else holds the list.
fn function_returns_fresh_array_lists(functions: &[Function], index: usize) -> bool {
    let Some(function) = functions.get(index) else {
        return false;
    };
    if !matches!(&function.result, Type::List(item) if matches!(**item, Type::Array(_))) {
        return false;
    }
    analysed_flag(Query::FreshArrayLists, function, || {
        let Some(flow) = ListFlow::new(function, functions) else {
            return false;
        };
        function.code.iter().enumerate().all(|(ip, instruction)| {
            if !matches!(instruction.op, Op::Return) {
                return true;
            }
            let Some(Op::MakeList(count)) = ip
                .checked_sub(1)
                .filter(|_| !flow.jump_targets[ip])
                .map(|made| &function.code[made].op)
            else {
                return false;
            };
            *count > 0
                && (0..*count).all(|from_top| {
                    operand_producer(&flow, ip - 1, from_top).is_some_and(|item| {
                        match &function.code[item].op {
                            Op::Array(_, _) => true,
                            Op::Call(target, _) => {
                                function_returns_fresh_arrays(functions, *target)
                            }
                            _ => false,
                        }
                    })
                })
        })
    })
}

/// Whether every array `functions[index]` returns was made by the function and is held by
/// nothing else: the result of an array kernel, of a call to such a function, or a local that is
/// exclusive.
fn function_returns_fresh_arrays(functions: &[Function], index: usize) -> bool {
    let Some(function) = functions.get(index) else {
        return false;
    };
    if !matches!(function.result, Type::Array(_)) {
        return false;
    }
    analysed_flag(Query::FreshArrays, function, || {
        function_returns_fresh_arrays_unchecked(functions, function)
    })
}

fn function_returns_fresh_arrays_unchecked(functions: &[Function], function: &Function) -> bool {
    let Some(flow) = ListFlow::new(function, functions) else {
        return false;
    };
    function.code.iter().enumerate().all(|(ip, instruction)| {
        if !matches!(instruction.op, Op::Return) {
            return true;
        }
        ip > 0
            && !flow.jump_targets[ip]
            && match &function.code[ip - 1].op {
                Op::Array(_, _) => true,
                Op::Call(target, _) => function_returns_fresh_arrays(functions, *target),
                Op::Load(slot) => array_local_is_exclusive(&flow, *slot).is_ok(),
                _ => false,
            }
    })
}

/// Whether the `Store` at `ip` gives a row read out of a list of rows a name (`let row = grid[i]`,
/// `for row in grid`). The list goes on holding the row, so a name that is only read is one more
/// holder and nothing else.
fn names_a_row(function: &Function, stack_at_ip: &[Option<Rc<Vec<Type>>>], ip: usize) -> bool {
    let Some(read) = ip.checked_sub(1) else {
        return false;
    };
    matches!(function.code[read].op, Op::Index)
        && stack_at_ip
            .get(read)
            .and_then(Option::as_ref)
            .and_then(|stack| stack.get(stack.len().checked_sub(2)?))
            .is_some_and(collections::is_rows)
}

/// The types before each instruction of `function`, worked out once while analyses are kept.
/// `blocking_ip` is where inference stopped, if it did.
fn infer_native_types(
    function: &Function,
    functions: &[Function],
    records: &[guion_model::RecordDefinition],
    blocking_ip: &mut Option<usize>,
) -> Option<Rc<NativeTypeStates>> {
    let key = std::ptr::from_ref(function) as usize;
    let keeps = keeps_analyses();
    let known = ANALYSIS.with(|analysis| analysis.borrow().types.get(&key).cloned());
    if let Some((types, stopped)) = known {
        *blocking_ip = stopped;
        return types;
    }
    let types = find_native_types(function, functions, records, blocking_ip).map(Rc::new);
    if keeps {
        let found = (types.clone(), *blocking_ip);
        ANALYSIS.with(|analysis| analysis.borrow_mut().types.insert(key, found));
    }
    types
}

fn find_native_types(
    function: &Function,
    functions: &[Function],
    records: &[guion_model::RecordDefinition],
    blocking_ip: &mut Option<usize>,
) -> Option<NativeTypeStates> {
    *blocking_ip = None;
    if too_large_for_native(function) {
        return None;
    }
    // A list or map handed through a call, or updated and returned, is only updated in place
    // when its owner is known exactly, and machine code passes collections as shared handles
    // whose other holders it cannot see. Such functions run in the VM, where ownership is exact
    // and the update is in place, instead of copying the whole collection on every call.
    // Text built the same way, `set s = add(s, piece)` over `return s + piece`, is the same case.
    let appends_text = is_text_appender(function)
        && functions.iter().any(|caller| {
            caller.code.windows(2).any(|pair| {
                matches!(&pair[0].op, Op::Call(target, _)
                        if functions.get(*target).is_some_and(|callee| callee.name == function.name))
                    && matches!(pair[1].op, Op::Store(_) | Op::Return)
            })
        });
    if appends_text {
        *blocking_ip = Some(0);
        return None;
    }
    for (ip, instruction) in function.code.iter().enumerate() {
        let next = function.code.get(ip + 1).map(|next| &next.op);
        let hands_collection_on = match &instruction.op {
            // An update that hands back a list is made in machine code where the list's holders
            // can be told at run time (see `owner_tracked_update`). Every way into such a
            // function marks its list arguments: a direct call, a call through a function value
            // (the caller marks them as for a direct call), the interpreter's entry (from the
            // value's holders) and a batch (which takes no list or array per element).
            Op::ListPush | Op::ListSet => {
                let tracked = owner_tracked_update(function, functions, ip);
                if matches!(instruction.op, Op::ListSet) {
                    matches!(next, Some(Op::Return)) && !tracked
                } else {
                    // A push the interpreter always copies needs no holder told.
                    !tracked && !push_always_copies(function, functions, ip)
                }
            }
            Op::Call(target, _) => {
                matches!(next, Some(Op::Store(_) | Op::Return))
                    && functions.get(*target).is_some_and(|callee| {
                        is_text_appender(callee)
                            // Who holds a map is looked up where it is changed.
                            || (matches!(callee.result, Type::List(_))
                                && callee.parameters.contains(&callee.result)
                                // A callee whose only updates are decided at run time from who
                                // holds the list (see `owner_tracked_update`) copies what this
                                // function still holds, as the interpreter does.
                                && !owner_tracked_callee(callee, functions)
                                // A callee that only hands the collection back copies nothing.
                                && callee.code.iter().any(|inner| {
                                    matches!(
                                        inner.op,
                                        Op::MapSet
                                            | Op::ListPush
                                            | Op::ListSet
                                            | Op::ListPushLocal(_)
                                            | Op::ListSetLocal(_)
                                            | Op::Collection(_)
                                            | Op::CollectionLocal(_, _)
                                            | Op::Call(_, _)
                                    )
                                }))
                    })
            }
            _ => false,
        };
        if hands_collection_on {
            *blocking_ip = Some(ip);
            return None;
        }
    }
    // `return map_set(m, ..)` lets go of the function's own names for the map first, so whether
    // the update is in place turns on who holds it outside. A direct call says so (see
    // `map_releasing_functions`); a call through a function value cannot, as what a closure
    // captured is held by the closure, so a function made into a value stays in the interpreter.
    if let Some(at) = function.code.windows(2).position(|pair| {
        matches!(pair[0].op, Op::MapSet | Op::Call(_, _)) && matches!(pair[1].op, Op::Return)
    }) {
        let index = functions
            .iter()
            .position(|other| std::ptr::eq(other, function))
            .or_else(|| {
                functions
                    .iter()
                    .position(|other| other.name == function.name)
            });
        if index.is_none_or(|index| {
            function_value_targets(functions).contains(&index)
                && map_releasing_functions(functions)[index]
        }) {
            *blocking_ip = Some(at);
            return None;
        }
    }
    if let Some(blocker) = collections::collection_blocker(function, functions) {
        *blocking_ip = Some(blocker);
        return None;
    }
    let takes_rows = collections::tracks_rows(function, functions);
    let taken_rows = collections::taken_row_locals(function);
    let followed_lists = followed_list_locals(function, functions);
    let takes_from = collections::row_list_locals(function, functions);
    let is_followed = |slot: usize| followed_lists.get(slot).copied().unwrap_or(false);
    // A list of rows whose rows are counted is handed back with what its rows share: nothing in
    // machine code calls such a function.
    let returns_counted_rows = takes_rows && collections::is_rows(&function.result);
    if returns_counted_rows && collections::is_planes(&function.result) {
        *blocking_ip = Some(0);
        return None;
    }
    if let Some(blocker) =
        list_returns_blocker(function, functions, false).filter(|_| !returns_counted_rows)
    {
        *blocking_ip = Some(blocker);
        return None;
    }
    // A count found at run time needs a caller that marks what it holds, which every way into
    // the function does (see the list updates above).
    if let Err(blocker) = array_reuse_plan(function, functions) {
        *blocking_ip = Some(blocker);
        return None;
    }
    if let Some(blocker) = list_push_ownership_blocker(function, functions) {
        *blocking_ip = Some(blocker);
        return None;
    }
    let mut records_before_update = false;
    if let Some(first_update) = function
        .code
        .iter()
        .position(|instruction| matches!(instruction.op, Op::ListSetLocal(_)))
    {
        *blocking_ip = Some(first_update);
        // A list handle can be shared by a record created earlier in the function.
        // Until the verifier can prove uniqueness, don't compile local in-place
        // updates across that potential alias.
        // An update decided at run time (`counted_list_set_local`) copies a list a record
        // holds.
        let all_counted = function
            .code
            .iter()
            .all(|instruction| match instruction.op {
                Op::ListSetLocal(slot) => counted_list_set_local(function, functions, slot),
                _ => true,
            });
        // Whether the record can hold the list that is updated is asked once the types are
        // known (`record_holds_updated_list`).
        records_before_update = !all_counted;
        if function.code.iter().any(|instruction| {
            matches!(instruction.op, Op::ListSetLocal(slot) if slot < function.parameters.len())
        }) {
            return None;
        }
        // A list handed to a call is not the only holder after it: the callee may return it,
        // and the interpreter then copies it on the update. Machine code updates in place.
        let updated: Vec<usize> = function
            .code
            .iter()
            .filter_map(|instruction| match instruction.op {
                Op::ListSetLocal(slot) => Some(slot),
                _ => None,
            })
            .collect();
        if let Some(flow) = ListFlow::new(function, functions) {
            for (ip, instruction) in function.code.iter().enumerate() {
                if let Op::Load(slot) = instruction.op {
                    // Whether a list of rows has another holder is found when one is taken.
                    if updated.contains(&slot) && !takes_from[slot] && !is_followed(slot) {
                        if let Err(at) = flow.load_is_read_only(ip, &flow.alias_stores) {
                            if matches!(
                                function.code.get(at).map(|next| &next.op),
                                Some(Op::Call(_, _) | Op::CallFn(_))
                            ) {
                                *blocking_ip = Some(at);
                                return None;
                            }
                        }
                    }
                }
            }
        }
        let mut read_fields = std::collections::HashSet::new();
        for instruction in &function.code[..first_update] {
            if let Op::GetField(record_index, field_index) = instruction.op {
                let field = records.get(record_index)?.fields.get(field_index)?;
                if matches!(&field.ty, Type::List(item) if matches!(**item, Type::Float64 | Type::Int | Type::Bool))
                    && !read_fields.insert((record_index, field_index))
                {
                    return None;
                }
            }
        }
    }
    let is_numeric = |ty: &Type| matches!(ty, Type::Int | Type::Float64);
    let is_native_item = |ty: &Type| is_numeric(ty) || *ty == Type::Bool;
    // An item a list keeps by its handle, or as a block of words of its own.
    let is_kept_item = |ty: &Type| {
        *ty == Type::Text
            || layout_record_index(ty, records).is_some()
            || native_value_record(ty, records)
    };
    let is_native_list_item = |ty: &Type| {
        is_native_item(ty)
            || matches!(
                ty,
                Type::Text
                    | Type::Bytes
                    | Type::List(_)
                    | Type::Map(_)
                    | Type::Option(_)
                    | Type::Result(_, _)
                    | Type::TaskError
                    | Type::Json
                    | Type::JsonError
                    | Type::FileError
                    | Type::HttpError
                    | Type::NativeResource(_)
                    | Type::Array(_)
                    | Type::Record(_)
            )
    };
    let is_native_parameter = |ty: &Type| {
        is_native_item(ty)
            || native_fn_type_ok(ty, records)
            || matches!(
                ty,
                Type::Array(_)
                    | Type::Text
                    | Type::Bytes
                    | Type::List(_)
                    | Type::Map(_)
                    | Type::Option(_)
                    | Type::Result(_, _)
                    | Type::TaskError
                    | Type::Json
                    | Type::JsonError
                    | Type::FileError
                    | Type::HttpError
                    | Type::NativeResource(_)
            )
            || matches!(ty, Type::Record(name) if records.iter().any(|record| record.name == *name))
    };
    if function.code.is_empty()
        || native_result_types(&function.result, records).is_none()
        || !function.parameters.iter().all(is_native_parameter)
    {
        return None;
    }
    let alias_stores = list_alias_store_set(function, functions);
    // The locals an update in place is made to anywhere in the function.
    let mut updated_lists = vec![false; function.local_count];
    for instruction in &function.code {
        if let Some(slot) = collections::list_update_slot(&instruction.op) {
            *updated_lists.get_mut(slot)? = true;
        }
    }
    let cleared_locals = collections::cleared_locals(function);
    let mut initial = vec![None; function.local_count];
    for (index, ty) in function.parameters.iter().enumerate() {
        initial[index] = Some(ty.clone());
    }
    let mut states: Vec<Option<ReachedTypes>> = vec![None; function.code.len()];
    let mut stack_at_ip = vec![None; function.code.len()];
    let mut locals_at_ip = vec![None; function.code.len()];
    states[0] = Some(ReachedTypes {
        stack: Rc::new(Vec::new()),
        locals: Rc::new(initial),
    });
    let mut pending = VecDeque::from([0]);
    // The same bounds as `too_large_for_native`, counted as the rows are made: a function with
    // an instruction `stack_depths` does not know is measured only here.
    let targets = jump_targets(function);
    let (mut cells, mut join_cells) = (0_usize, 0_usize);
    while let Some(ip) = pending.pop_front() {
        *blocking_ip = Some(ip);
        let reached = states[ip].clone()?;
        let mut state = TypeState {
            stack: reached.stack.to_vec(),
            locals: Rc::clone(&reached.locals),
        };
        if stack_at_ip[ip].is_none() {
            let width = state.stack.len().saturating_add(function.local_count);
            cells = cells.saturating_add(width);
            if targets[ip] {
                join_cells = join_cells.saturating_add(width);
            }
            if cells > MAX_NATIVE_ANALYSIS_CELLS || join_cells > MAX_NATIVE_JOIN_CELLS {
                return None;
            }
        }
        stack_at_ip[ip] = Some(reached.stack);
        locals_at_ip[ip] = Some(reached.locals);
        let op = &function.code[ip].op;
        match op {
            Op::Const(Value::Int(value)) => {
                value.to_i64()?;
                state.stack.push(Type::Int);
            }
            Op::Const(Value::Text(_)) => state.stack.push(Type::Text),
            Op::Args => state.stack.push(Type::List(Box::new(Type::Text))),
            Op::Const(Value::Bytes(_)) => state.stack.push(Type::Bytes),
            Op::Const(Value::Float64(_)) => state.stack.push(Type::Float64),
            Op::Const(Value::Bool(_)) => state.stack.push(Type::Bool),
            Op::Const(Value::Unit) => state.stack.push(Type::Unit),
            Op::Constant(constant) => {
                if !native_constant(constant, records) {
                    return None;
                }
                state.stack.push(constant.ty.clone());
            }
            Op::Load(slot) => state.stack.push(state.locals.get(*slot)?.clone()?),
            Op::GetField(record_index, field_index) => {
                let definition = records.get(*record_index)?;
                if state.stack.pop()? != Type::Record(definition.name.to_string()) {
                    return None;
                }
                let field_type = definition.fields.get(*field_index)?.ty.clone();
                // An Array field of a record the arena holds as a value is read through the
                // bridge as a view of the array the record already owns; a record of words has
                // no such field (its layout excludes arrays).
                state.stack.push(field_type);
            }
            Op::MakeRecord(record_index, count) => {
                let definition = records.get(*record_index)?;
                if *count != definition.fields.len() {
                    return None;
                }
                let start = state.stack.len().checked_sub(*count)?;
                if state.stack[start..]
                    != definition
                        .fields
                        .iter()
                        .map(|field| field.ty.clone())
                        .collect::<Vec<_>>()
                {
                    return None;
                }
                state.stack.truncate(start);
                state.stack.push(Type::Record(definition.name.to_string()));
            }
            Op::Store(slot) => {
                let ty = state.stack.pop()?;
                if matches!(&ty, Type::List(item) if is_native_item(item))
                    && !alias_stores.get(ip).copied().unwrap_or(false)
                    && !is_followed(*slot)
                    && !(!*updated_lists.get(*slot)? && names_a_row(function, &stack_at_ip, ip))
                    && !matches!(
                        function.code.get(ip.wrapping_sub(1))?.op,
                        Op::GetField(_, _)
                            | Op::MakeList(_)
                            | Op::MakeTypedList(_)
                            | Op::Constant(_)
                            | Op::ListSet
                            | Op::ListPush
                            | Op::HigherOrder(_)
                            | Op::List(_)
                            | Op::Call(_, _)
                            | Op::SortBy(_)
                            | Op::SortByKey(_)
                            | Op::SortByIntKey(_)
                            | Op::MergeSortedByIntKey(_)
                            | Op::SortNatural
                            | Op::ParallelMap(_)
                            | Op::CallFn(_)
                            | Op::Unwrap
                            | Op::TryResult
                            | Op::GetError
                            | Op::Collection(_)
                            | Op::CollectionLocal(_, _)
                            // The list a codec makes of bytes (`bytes_to_ints`).
                            | Op::Codec(_)
                    )
                    && !owner_tracked_local(function, functions, *slot)
                    && !counted_list_push_local(function, functions, *slot)
                {
                    return None;
                }
                // A list a function value returned may be its argument or a list it captured:
                // its holders are not known here, so the function that binds it may only read
                // it. Updating it in place (or pushing to it) stays in the interpreter, where
                // the holder count is exact.
                if matches!(&ty, Type::List(_))
                    && matches!(function.code.get(ip.wrapping_sub(1))?.op, Op::CallFn(_))
                    && *updated_lists.get(*slot)?
                {
                    return None;
                }
                // A list unwrapped from an Option or Result is held by the value too, so the
                // function that binds it may only read it.
                let unwrapped = matches!(
                    function.code.get(ip.wrapping_sub(1))?.op,
                    Op::Unwrap | Op::GetError | Op::TryResult
                );
                if unwrapped && matches!(&ty, Type::List(_)) && *updated_lists.get(*slot)? {
                    return None;
                }
                match state.locals.get(*slot)? {
                    // A local the compiler lets go of by storing `Unit` holds nothing after it,
                    // and the next store decides what it holds again.
                    Some(existing)
                        if *existing != ty
                            && (ty == Type::Unit || *existing == Type::Unit)
                            && cleared_locals.get(*slot).copied().unwrap_or(false) =>
                    {
                        *Rc::make_mut(&mut state.locals).get_mut(*slot)? = Some(ty);
                    }
                    Some(existing) if *existing != ty => return None,
                    Some(_) => {}
                    None => *Rc::make_mut(&mut state.locals).get_mut(*slot)? = Some(ty),
                }
            }
            Op::Pop => {
                state.stack.pop()?;
            }
            Op::Assert => {
                if state.stack.pop()? != Type::Bool {
                    return None;
                }
                state.stack.push(Type::Unit);
            }
            Op::AssertValues => {
                if state.stack.pop()? != Type::Bool {
                    return None;
                }
                state.stack.pop()?;
                state.stack.pop()?;
            }
            // Always deoptimizes, so its operands may be of any type machine code holds.
            Op::AssertFail { operands, message } => {
                for _ in 0..usize::from(*operands) * 2 + usize::from(*message) {
                    state.stack.pop()?;
                }
            }
            // Scalars and Text cross the bridge; a record, list or enum shown as text keeps the
            // function in the interpreter.
            Op::Show(_) | Op::Format(_) => {
                for _ in 0..guion_vm_core::show_arity(op)? {
                    if !matches!(
                        state.stack.pop()?,
                        Type::Int | Type::Float64 | Type::Bool | Type::Text
                    ) {
                        return None;
                    }
                }
                state.stack.push(Type::Text);
            }
            Op::Add | Op::Subtract | Op::Multiply | Op::Divide => {
                let right = state.stack.pop()?;
                let left = state.stack.pop()?;
                if left != right
                    || (!is_numeric(&left) && !(matches!(op, Op::Add) && left == Type::Text))
                {
                    return None;
                }
                state.stack.push(left);
            }
            Op::Codec(function) if function.is_integer_bit_operation() => {
                for _ in 0..function.arity() {
                    if state.stack.pop()? != Type::Int {
                        return None;
                    }
                }
                state.stack.push(Type::Int);
            }
            Op::IntToFloat => {
                if state.stack.pop()? != Type::Int {
                    return None;
                }
                state.stack.push(Type::Float64);
            }
            Op::FloatToInt => {
                if state.stack.pop()? != Type::Float64 {
                    return None;
                }
                state.stack.push(Type::Int);
            }
            Op::RandomSeed | Op::RandomAdvance | Op::RandomBits => {
                if state.stack.pop()? != Type::Int {
                    return None;
                }
                state.stack.push(Type::Int);
            }
            Op::RandomUnitFloat => {
                if state.stack.pop()? != Type::Int {
                    return None;
                }
                state.stack.push(Type::Float64);
            }
            Op::RandomBelow => {
                if state.stack.pop()? != Type::Int || state.stack.pop()? != Type::Int {
                    return None;
                }
                state.stack.push(Type::Int);
            }
            Op::Math(function) => {
                for _ in 0..function.arity() {
                    if state.stack.pop()? != Type::Float64 {
                        return None;
                    }
                }
                state.stack.push(Type::Float64);
            }
            Op::FloatSqrt => {
                if state.stack.pop()? != Type::Float64 {
                    return None;
                }
                state.stack.push(Type::Float64);
            }
            Op::Remainder => {
                if state.stack.pop()? != Type::Int || state.stack.pop()? != Type::Int {
                    return None;
                }
                state.stack.push(Type::Int);
            }
            Op::IntegerDivide | Op::FloorDivide => {
                if state.stack.pop()? != Type::Int || state.stack.pop()? != Type::Int {
                    return None;
                }
                state.stack.push(Type::Int);
            }
            Op::Negate => {
                let ty = state.stack.pop()?;
                if !is_numeric(&ty) {
                    return None;
                }
                state.stack.push(ty);
            }
            Op::Not => {
                if state.stack.pop()? != Type::Bool {
                    return None;
                }
                state.stack.push(Type::Bool);
            }
            Op::JsonTryText => {
                if state.stack.pop()? != Type::Json {
                    return None;
                }
                state.stack.push(Type::Result(
                    Box::new(Type::Text),
                    Box::new(Type::JsonError),
                ));
            }
            Op::JsonTryGet => {
                if state.stack.pop()? != Type::Text || state.stack.pop()? != Type::Json {
                    return None;
                }
                state.stack.push(Type::Result(
                    Box::new(Type::Json),
                    Box::new(Type::JsonError),
                ));
            }
            Op::JsonTryInt => {
                if state.stack.pop()? != Type::Json {
                    return None;
                }
                state
                    .stack
                    .push(Type::Result(Box::new(Type::Int), Box::new(Type::JsonError)));
            }
            Op::JsonParse => {
                if state.stack.pop()? != Type::Text {
                    return None;
                }
                state.stack.push(Type::Result(
                    Box::new(Type::Json),
                    Box::new(Type::JsonError),
                ));
            }
            Op::FileNextLine => {
                if !matches!(state.stack.pop()?, Type::NativeResource(_)) {
                    return None;
                }
                state.stack.push(Type::Result(
                    Box::new(Type::Option(Box::new(Type::Record("SourceLine".into())))),
                    Box::new(Type::FileError),
                ));
            }
            Op::IsOk => {
                if !matches!(state.stack.pop()?, Type::Result(_, _)) {
                    return None;
                }
                state.stack.push(Type::Bool);
            }
            Op::IsSome => {
                if !matches!(state.stack.pop()?, Type::Option(_)) {
                    return None;
                }
                state.stack.push(Type::Bool);
            }
            Op::Unwrap => {
                let ty = state.stack.pop()?;
                match ty {
                    // A list inside a Result or Option may be the interpreter's own value, not a
                    // native list descriptor; reading it out adopts it as one (see
                    // `adopt_list_payload`), for the lists machine code can adopt.
                    Type::Result(ok, _) | Type::Option(ok)
                        if !matches!(*ok, Type::List(_)) || native_adoptable_list(&ok) =>
                    {
                        state.stack.push(*ok)
                    }
                    _ => return None,
                }
            }
            // `?` takes the value out, or returns the `Err` it was given as it stands.
            Op::TryResult => {
                let Type::Result(ok, error) = state.stack.pop()? else {
                    return None;
                };
                if !matches!(&function.result, Type::Result(_, wanted) if *wanted == error)
                    || matches!(*ok, Type::List(_)) && !native_adoptable_list(&ok)
                {
                    return None;
                }
                state.stack.push(*ok);
            }
            Op::GetError => {
                let Type::Result(_, error) = state.stack.pop()? else {
                    return None;
                };
                if matches!(*error, Type::List(_)) {
                    return None;
                }
                state.stack.push(*error);
            }
            Op::MakeOk => {
                let Type::Result(ok, _) = &function.result else {
                    return None;
                };
                if state.stack.pop()? != **ok {
                    return None;
                }
                state.stack.push(function.result.clone());
            }
            Op::MakeErr => {
                let Type::Result(_, error) = &function.result else {
                    return None;
                };
                if state.stack.pop()? != **error {
                    return None;
                }
                state.stack.push(function.result.clone());
            }
            Op::MakeSome => {
                let value = state.stack.pop()?;
                state.stack.push(Type::Option(Box::new(value)));
            }
            Op::MakeNone => {
                if !matches!(function.result, Type::Option(_)) {
                    return None;
                }
                state.stack.push(function.result.clone());
            }
            Op::Length => {
                match state.stack.pop()? {
                    Type::List(item) if is_native_list_item(&item) => {}
                    Type::Text | Type::Map(_) | Type::Bytes => {}
                    _ => return None,
                }
                state.stack.push(Type::Int);
            }
            Op::MakeList(count) => {
                let start = state.stack.len().checked_sub(*count)?;
                let item_type = state.stack.get(start).cloned()?;
                if !is_native_list_item(&item_type)
                    || state.stack[start..].iter().any(|ty| *ty != item_type)
                {
                    return None;
                }
                // A native-layout record is a descriptor over words in a stack slot that the
                // next run of the same code overwrites. A record of scalars is copied into the
                // arena for the list; one with a list field has no such copy, so it stays out.
                state.stack.truncate(start);
                state.stack.push(Type::List(Box::new(item_type)));
            }
            Op::MakeTypedList(item_type) => {
                if !is_native_list_item(item_type) {
                    return None;
                }
                state.stack.push(Type::List(Box::new(item_type.clone())));
            }
            Op::MakeTypedMap(item_type) => {
                if !is_native_parameter(item_type) {
                    return None;
                }
                state.stack.push(Type::Map(Box::new(item_type.clone())));
            }
            Op::MakeMap(count) => {
                let start = state.stack.len().checked_sub(count.checked_mul(2)?)?;
                let entries = state.stack.split_off(start);
                let item = entries.get(1)?.clone();
                let fits = is_native_parameter(&item)
                    && entries
                        .chunks_exact(2)
                        .all(|entry| entry[0] == Type::Text && entry[1] == item);
                if !fits {
                    return None;
                }
                state.stack.push(Type::Map(Box::new(item)));
            }
            Op::JsonArray => state.stack.push(Type::Json),
            Op::JsonObject => state.stack.push(Type::Json),
            Op::JsonInt => {
                if state.stack.pop()? != Type::Int {
                    return None;
                }
                state.stack.push(Type::Json);
            }
            Op::JsonText => {
                if state.stack.pop()? != Type::Text {
                    return None;
                }
                state.stack.push(Type::Json);
            }
            Op::FileOpenLines => {
                if state.stack.pop()? != Type::Text {
                    return None;
                }
                state.stack.push(Type::Result(
                    Box::new(Type::NativeResource("FileReader".into())),
                    Box::new(Type::FileError),
                ));
            }
            Op::FileClose => {
                if state.stack.pop()? != Type::NativeResource("FileReader".into()) {
                    return None;
                }
                state.stack.push(Type::Result(
                    Box::new(Type::Unit),
                    Box::new(Type::FileError),
                ));
            }
            Op::TextCollapseWhitespace => {
                if state.stack.pop()? != Type::Text {
                    return None;
                }
                state.stack.push(Type::Text);
            }
            Op::TimeParseTimestamp => {
                if state.stack.pop()? != Type::Text {
                    return None;
                }
                state.stack.push(Type::Result(
                    Box::new(Type::Record("Instant".into())),
                    Box::new(Type::FileError),
                ));
            }
            Op::TimeFormatUtc => {
                if state.stack.pop()? != Type::Record("Instant".into()) {
                    return None;
                }
                state.stack.push(Type::Text);
            }
            // `map_get(map, key)`: the value's type is the map's, so no fixed signature says it.
            Op::MapGetOption => {
                if state.stack.pop()? != Type::Text {
                    return None;
                }
                let Type::Map(value) = state.stack.pop()? else {
                    return None;
                };
                // A list read out of a map has to be adopted, which an `Option` does not do.
                if !is_native_parameter(&value) || matches!(*value, Type::List(_)) {
                    return None;
                }
                state.stack.push(Type::Option(value));
            }
            op if native_host_arity(op).is_some() => {
                let (operands, result) = native_host_signature(op)?;
                for expected in operands.iter().rev() {
                    if &state.stack.pop()? != expected {
                        return None;
                    }
                }
                state.stack.push(result);
            }
            Op::Array(function, element) => {
                if !native_array_function(*function) || !function.element_class().accepts(*element)
                {
                    return None;
                }
                let (operands, result) = function.signature(*element);
                // Scalars and arrays are words; the lists of scalars (a shape, the items of
                // `array_to_list`, the parts of `array_concat`) and bytes cross as handles
                // the bridge reads and writes.
                let native_type = |ty: &Type| match ty {
                    Type::Int | Type::Float64 | Type::Bool | Type::Array(_) | Type::Bytes => true,
                    Type::List(item) => {
                        matches!(
                            **item,
                            Type::Int | Type::Float64 | Type::Bool | Type::Array(_)
                        )
                    }
                    _ => false,
                };
                if !native_type(&result) {
                    return None;
                }
                for operand in operands.iter().rev() {
                    let actual = state.stack.pop()?;
                    let matches = match operand {
                        guion_model::ArrayOperand::Exact(expected) => actual == *expected,
                        guion_model::ArrayOperand::AnyArray => matches!(actual, Type::Array(_)),
                    };
                    if !matches || !native_type(&actual) {
                        return None;
                    }
                }
                state.stack.push(result);
            }
            Op::List(function) => {
                use guion_model::ListFunction as L;
                if !native_list_function(*function) && *function != L::Argsort {
                    return None;
                }
                // Lists of `Int`, `Float64` and `Text` have native descriptors the bridge can
                // read and write; anything else keeps the function in the interpreter.
                let native_item = |ty: &Type| matches!(ty, Type::Int | Type::Float64 | Type::Text);
                let pop_list = |stack: &mut Vec<Type>| match stack.pop()? {
                    Type::List(item) if native_item(&item) => Some(*item),
                    _ => None,
                };
                let result = match function {
                    // A list of records is sliced too: a handle list by its words, the
                    // interpreter's list as values (see `slice_record_list`).
                    L::Slice => {
                        if state.stack.pop()? != Type::Int || state.stack.pop()? != Type::Int {
                            return None;
                        }
                        match state.stack.pop()? {
                            Type::List(item)
                                if native_item(&item)
                                    || records.iter().any(|record| {
                                        matches!(&*item, Type::Record(name) if record.name == *name)
                                    }) =>
                            {
                                Type::List(item)
                            }
                            _ => return None,
                        }
                    }
                    // Two lists of records are joined by their words (`concat_record_lists`).
                    L::Concat => {
                        let Type::List(right) = state.stack.pop()? else {
                            return None;
                        };
                        if !native_item(&right)
                            && !records.iter().any(
                                |record| matches!(&*right, Type::Record(name) if record.name == *name),
                            )
                        {
                            return None;
                        }
                        if state.stack.pop()? != Type::List(right.clone()) {
                            return None;
                        }
                        Type::List(right)
                    }
                    L::Reverse => Type::List(Box::new(pop_list(&mut state.stack)?)),
                    L::Contains | L::IndexOf | L::Count => {
                        let value = state.stack.pop()?;
                        if pop_list(&mut state.stack)? != value {
                            return None;
                        }
                        match function {
                            L::Contains => Type::Bool,
                            L::IndexOf => Type::Option(Box::new(Type::Int)),
                            _ => Type::Int,
                        }
                    }
                    L::Range | L::RangeStep => {
                        for _ in 0..function.arity() {
                            if state.stack.pop()? != Type::Int {
                                return None;
                            }
                        }
                        Type::List(Box::new(Type::Int))
                    }
                    L::Sum | L::SumFloat | L::Min | L::Max => {
                        let item = pop_list(&mut state.stack)?;
                        match (function, &item) {
                            (L::Sum, Type::Int) | (L::SumFloat, Type::Float64) => item,
                            (L::Min | L::Max, Type::Int | Type::Float64) => {
                                Type::Option(Box::new(item))
                            }
                            _ => return None,
                        }
                    }
                    L::Take => {
                        if pop_list(&mut state.stack)? != Type::Int {
                            return None;
                        }
                        Type::List(Box::new(pop_list(&mut state.stack)?))
                    }
                    L::Argsort => {
                        let item = pop_list(&mut state.stack)?;
                        if !matches!(item, Type::Int | Type::Float64) {
                            return None;
                        }
                        Type::List(Box::new(Type::Int))
                    }
                };
                state.stack.push(result);
            }
            Op::TextSlice => {
                if state.stack.pop()? != Type::Int
                    || state.stack.pop()? != Type::Int
                    || state.stack.pop()? != Type::Text
                {
                    return None;
                }
                state.stack.push(Type::Text);
            }
            Op::TextFind => {
                if state.stack.pop()? != Type::Int
                    || state.stack.pop()? != Type::Text
                    || state.stack.pop()? != Type::Text
                {
                    return None;
                }
                state.stack.push(Type::Int);
            }
            Op::TextSplit => {
                if state.stack.pop()? != Type::Text || state.stack.pop()? != Type::Text {
                    return None;
                }
                state.stack.push(Type::List(Box::new(Type::Text)));
            }
            Op::TextReplace => {
                if state.stack.pop()? != Type::Text
                    || state.stack.pop()? != Type::Text
                    || state.stack.pop()? != Type::Text
                {
                    return None;
                }
                state.stack.push(Type::Text);
            }
            Op::TextTrim | Op::TextLower | Op::TextUpper => {
                if state.stack.pop()? != Type::Text {
                    return None;
                }
                state.stack.push(Type::Text);
            }
            Op::NumberToText => {
                if !matches!(state.stack.pop()?, Type::Int | Type::Float64) {
                    return None;
                }
                state.stack.push(Type::Text);
            }
            Op::TextJoin => {
                if state.stack.pop()? != Type::Text
                    || state.stack.pop()? != Type::List(Box::new(Type::Text))
                {
                    return None;
                }
                state.stack.push(Type::Text);
            }
            Op::MapHas => {
                if state.stack.pop()? != Type::Text {
                    return None;
                }
                if !matches!(state.stack.pop()?, Type::Map(_)) {
                    return None;
                }
                state.stack.push(Type::Bool);
            }
            Op::MapKeys => {
                if !matches!(state.stack.pop()?, Type::Map(_)) {
                    return None;
                }
                state.stack.push(Type::List(Box::new(Type::Text)));
            }
            Op::JsonIndex => {
                if state.stack.pop()? != Type::Int || state.stack.pop()? != Type::Json {
                    return None;
                }
                state.stack.push(Type::Json);
            }
            Op::JsonGet => {
                if state.stack.pop()? != Type::Text || state.stack.pop()? != Type::Json {
                    return None;
                }
                state.stack.push(Type::Json);
            }
            Op::JsonStringify => {
                if state.stack.pop()? != Type::Json {
                    return None;
                }
                state.stack.push(Type::Text);
            }
            Op::JsonSetLocal(slot) => {
                if state.stack.pop()? != Type::Json
                    || state.stack.pop()? != Type::Text
                    || state.locals.get(*slot).and_then(Option::as_ref) != Some(&Type::Json)
                {
                    return None;
                }
            }
            Op::ArraySetLocal(slot) => {
                let value = state.stack.pop()?;
                if state.stack.pop()? != Type::Int {
                    return None;
                }
                let Some(Type::Array(element)) = state.locals.get(*slot)?.clone() else {
                    return None;
                };
                if value != element.scalar_type() {
                    return None;
                }
            }
            Op::JsonPushLocal(slot) => {
                if state.stack.pop()? != Type::Json
                    || state.locals.get(*slot).and_then(Option::as_ref) != Some(&Type::Json)
                {
                    return None;
                }
            }
            Op::WriteTextAtomic => {
                if state.stack.pop()? != Type::Text || state.stack.pop()? != Type::Text {
                    return None;
                }
                state.stack.push(Type::Result(
                    Box::new(Type::Unit),
                    Box::new(Type::FileError),
                ));
            }
            Op::MapSet => {
                let value_type = state.stack.pop()?;
                if state.stack.pop()? != Type::Text {
                    return None;
                }
                let Type::Map(item_type) = state.stack.pop()? else {
                    return None;
                };
                if value_type != *item_type || !is_native_parameter(&item_type) {
                    return None;
                }
                state.stack.push(Type::Map(item_type));
            }
            Op::TextChars => {
                if state.stack.pop()? != Type::Text {
                    return None;
                }
                state.stack.push(Type::List(Box::new(Type::Text)));
            }
            Op::Index => {
                let index_type = state.stack.pop()?;
                match state.stack.pop()? {
                    Type::List(item) if index_type == Type::Int && is_native_list_item(&item) => {
                        state.stack.push(*item);
                    }
                    // A map holds the interpreter's lists; one that is read out is adopted as a
                    // native list (`adopt_list_payload`).
                    Type::Map(item)
                        if index_type == Type::Text
                            && is_native_parameter(&item)
                            && (!matches!(*item, Type::List(_))
                                || native_adoptable_list(&item)
                                || matches!(&*item, Type::List(held)
                                    if matches!(**held, Type::Record(_)))) =>
                    {
                        state.stack.push(*item);
                    }
                    _ => return None,
                }
            }
            Op::ListPush => {
                let value_type = state.stack.pop()?;
                let Type::List(item_type) = state.stack.pop()? else {
                    return None;
                };
                if *item_type != value_type
                    || !(owner_tracked_item(&item_type, false)
                        || (copied_handle_item(&item_type, records)
                            && push_always_copies(function, functions, ip)))
                {
                    return None;
                }
                state.stack.push(Type::List(item_type));
            }
            Op::ListSet => {
                let value_type = state.stack.pop()?;
                if state.stack.pop()? != Type::Int {
                    return None;
                }
                let Type::List(item_type) = state.stack.pop()? else {
                    return None;
                };
                if *item_type != value_type || !is_native_item(&item_type) {
                    return None;
                }
                state.stack.push(Type::List(item_type));
            }
            Op::Equal | Op::NotEqual => {
                let right = state.stack.pop()?;
                let left = state.stack.pop()?;
                // A record of scalars (nested records included) is compared word by word.
                let scalar_record = native_inline_record(&left, records).is_some();
                // Any other record is compared by the interpreter's own equality, through the
                // bridge, on the values the arena holds for both.
                let value_record = matches!(&left, Type::Record(name)
                    if records.iter().any(|record| record.name == *name));
                if left != right
                    || !(is_numeric(&left)
                        || left == Type::Bool
                        || left == Type::Text
                        || scalar_record
                        || value_record
                        || matches!(left, Type::List(_))
                            && collections::is_compared_in_lists(&left))
                {
                    return None;
                }
                state.stack.push(Type::Bool);
            }
            Op::Less | Op::LessEqual | Op::Greater | Op::GreaterEqual => {
                let right = state.stack.pop()?;
                let left = state.stack.pop()?;
                if left != right || !is_numeric(&left) {
                    return None;
                }
                state.stack.push(Type::Bool);
            }
            Op::JumpIfFalse(_) => {
                if state.stack.pop()? != Type::Bool {
                    return None;
                }
            }
            Op::Jump(_) => {}
            Op::Call(target, argc) => {
                let callee = functions.get(*target)?;
                if *argc != callee.parameters.len()
                    || native_result_types(&callee.result, records).is_none()
                    || !callee.parameters.iter().all(is_native_parameter)
                {
                    return None;
                }
                let start = state.stack.len().checked_sub(*argc)?;
                if state.stack[start..] != callee.parameters {
                    return None;
                }
                state.stack.truncate(start);
                state.stack.push(callee.result.clone());
            }
            Op::MakeFn(target) => {
                let callee = functions.get(*target)?;
                let ty = Type::Fn(callee.parameters.clone(), Box::new(callee.result.clone()));
                // A function value no signature word can name (a record that is not a block of
                // words as a parameter) is only ever handed to a higher-order operation or a
                // sort, which the host runs; calling it from machine code needs the word.
                if !native_fn_type_ok(&ty, records)
                    && !(callee.parameters.iter().all(is_native_parameter)
                        && native_result_types(&callee.result, records).is_some())
                {
                    return None;
                }
                state.stack.push(ty);
            }
            Op::MakeClosure(target, captured) => {
                let callee = functions.get(*target)?;
                if *captured == 0 || *captured > callee.parameters.len() {
                    return None;
                }
                let start = state.stack.len().checked_sub(*captured)?;
                if state.stack[start..] != callee.parameters[..*captured]
                    || !callee.parameters[..*captured]
                        .iter()
                        .all(is_native_parameter)
                {
                    return None;
                }
                let ty = Type::Fn(
                    callee.parameters[*captured..].to_vec(),
                    Box::new(callee.result.clone()),
                );
                if !native_fn_type_ok(&ty, records)
                    && !(callee.parameters[*captured..]
                        .iter()
                        .all(is_native_parameter)
                        && native_result_types(&callee.result, records).is_some())
                {
                    return None;
                }
                state.stack.truncate(start);
                state.stack.push(ty);
            }
            Op::CallFn(argc) => {
                // The function value is on top, over its arguments.
                let Type::Fn(parameters, result) = state.stack.pop()? else {
                    return None;
                };
                let start = state.stack.len().checked_sub(*argc)?;
                if state.stack[start..] != parameters[..]
                    || !native_fn_type_ok(&Type::Fn(parameters.clone(), result.clone()), records)
                {
                    return None;
                }
                state.stack.truncate(start);
                state.stack.push(*result);
            }
            Op::SortNatural => {
                // `sort(xs)`: the host sorts a list of Int, Float64 or Text with the
                // interpreter's own code.
                let list = state.stack.pop()?;
                if !matches!(&list, Type::List(item) if matches!(**item, Type::Int | Type::Float64 | Type::Text))
                {
                    return None;
                }
                state.stack.push(list);
            }
            op if native_host_op_code(op).is_some_and(native_parallel_list_op) => {
                // `parallel_map` and `try_parallel_map`: the worker limit or the `Workers` record
                // is on top, over the function value (unless the instruction names it) and the
                // list. The workers run the function as the interpreter's workers do.
                let code = native_host_op_code(op)?;
                let limit = state.stack.pop()?;
                let limit_ok = if code == NATIVE_LIST_OP_PARALLEL_MAP {
                    limit == Type::Int
                } else {
                    matches!(&limit, Type::Record(name) if name == "Workers")
                        && scalar_record_index(&limit, records).is_some()
                };
                if !limit_ok {
                    return None;
                }
                let (parameters, result) =
                    match native_host_list_op(op).and_then(|host| host.static_target) {
                        Some(target) => {
                            let callee = functions.get(target)?;
                            (callee.parameters.clone(), callee.result.clone())
                        }
                        None => {
                            let Type::Fn(parameters, result) = state.stack.pop()? else {
                                return None;
                            };
                            (parameters, *result)
                        }
                    };
                let Type::List(item) = state.stack.pop()? else {
                    return None;
                };
                let is_record = |ty: &Type| native_value_record_tag(ty, records).is_some();
                let carried = |ty: &Type| is_native_item(ty) || *ty == Type::Text || is_record(ty);
                if parameters != [(*item).clone()]
                    || !(carried(&item) || native_higher_order_row_tag(&item).is_some())
                    || !carried(&result)
                {
                    return None;
                }
                state.stack.push(if code == NATIVE_LIST_OP_PARALLEL_MAP {
                    Type::Result(
                        Box::new(Type::List(Box::new(result))),
                        Box::new(Type::TaskError),
                    )
                } else {
                    Type::List(Box::new(Type::Result(
                        Box::new(result),
                        Box::new(Type::TaskError),
                    )))
                });
            }
            op if native_host_op_code(op).is_some() => {
                let code = native_host_op_code(op)?;
                let host_list_op = native_host_list_op(op);
                // The function value is on top, over the fold's initial value and the list; the
                // forms that name their function have none.
                let (parameters, result) =
                    match host_list_op.as_ref().and_then(|host| host.static_target) {
                        Some(target) => {
                            let callee = functions.get(target)?;
                            (callee.parameters.clone(), Box::new(callee.result.clone()))
                        }
                        None => {
                            let Type::Fn(parameters, result) = state.stack.pop()? else {
                                return None;
                            };
                            (parameters, result)
                        }
                    };
                if !native_fn_type_ok(&Type::Fn(parameters.clone(), result.clone()), records)
                    && !(parameters.iter().all(is_native_parameter)
                        && native_result_types(&result, records).is_some())
                {
                    return None;
                }
                let kind = match op {
                    Op::HigherOrder(kind) => *kind,
                    _ => HigherOrderKind::MapList,
                };
                let initial = if kind == HigherOrderKind::FoldList {
                    Some(state.stack.pop()?)
                } else {
                    None
                };
                let Type::List(item) = state.stack.pop()? else {
                    return None;
                };
                let item = *item;
                // A list of rows (lists of Int, Float64, Bool or Text) is walked by the host,
                // which hands each row to the function as a list argument.
                let rows = native_higher_order_row_tag(&item).is_some();
                // A list of records of scalars is a handle list of record pointers; the host walks
                // it, handing each record to the function.
                let record_items = scalar_record_index(&item, records).is_some();
                // Any other record is walked as the interpreter's values: the host hands each
                // one to the function.
                let value_items =
                    native_value_record_tag(&item, records).is_some() && !record_items;
                // Text is sorted, read in place; the other operations over it stay where they
                // are.
                let sorted_text = code >= NATIVE_LIST_OP_SORT_BY && item == Type::Text;
                if !is_native_item(&item) && !rows && !record_items && !value_items && !sorted_text
                {
                    return None;
                }
                let is_record = |ty: &Type| native_value_record_tag(ty, records).is_some();
                let produced = if code == NATIVE_LIST_OP_MERGE_SORTED_BY_INT_KEY {
                    // Rows merged by an Int key of their items: a list of the rows' items.
                    let Type::List(row_item) = &item else {
                        return None;
                    };
                    if !rows || parameters != [(**row_item).clone()] || *result != Type::Int {
                        return None;
                    }
                    Type::List(row_item.clone())
                } else if code >= NATIVE_LIST_OP_SORT_BY {
                    // The sorts run on lists of words, records, text (read in place) and rows.
                    // A row of Int, Float64 or Bool is handed to the function as the descriptor
                    // the list holds. A row of text is a list of handles into this function's
                    // arena, which the called function's own arena cannot read, so the host
                    // reads those rows out as the interpreter's values and runs the
                    // interpreter's sort on them (`native_list_op_run`).
                    if !matches!(item, Type::Int | Type::Float64 | Type::Bool | Type::Text)
                        && !record_items
                        && !value_items
                        && !rows
                    {
                        return None;
                    }
                    match code {
                        NATIVE_LIST_OP_SORT_BY => {
                            if parameters != [item.clone(), item.clone()] || *result != Type::Int {
                                return None;
                            }
                            Type::List(Box::new(item))
                        }
                        NATIVE_LIST_OP_SORT_BY_KEY => {
                            if parameters != [item.clone()]
                                || !matches!(*result, Type::Int | Type::Float64)
                            {
                                return None;
                            }
                            Type::List(Box::new(item))
                        }
                        NATIVE_LIST_OP_SORT_BY_INT_KEY => {
                            if parameters != [item.clone()] || *result != Type::Int {
                                return None;
                            }
                            Type::List(Box::new(item))
                        }
                        _ => {
                            if parameters != [item.clone()] || *result != Type::Int {
                                return None;
                            }
                            Type::List(Box::new(item))
                        }
                    }
                } else {
                    match kind {
                        HigherOrderKind::MapList => {
                            if parameters != [item.clone()]
                                || !(is_native_item(&result) || is_record(&result))
                            {
                                return None;
                            }
                            Type::List(result)
                        }
                        HigherOrderKind::TryMapList => {
                            if parameters != [item.clone()]
                                || !(is_native_item(&result) || is_record(&result))
                            {
                                return None;
                            }
                            Type::List(Box::new(Type::Result(result, Box::new(Type::TaskError))))
                        }
                        HigherOrderKind::FilterList => {
                            if parameters != [item.clone()] || *result != Type::Bool {
                                return None;
                            }
                            Type::List(Box::new(item))
                        }
                        HigherOrderKind::AnyList | HigherOrderKind::AllList => {
                            if parameters != [item.clone()] || *result != Type::Bool {
                                return None;
                            }
                            Type::Bool
                        }
                        _ => {
                            let accumulator = initial?;
                            if !(is_native_item(&accumulator) || is_record(&accumulator))
                                || parameters != [accumulator.clone(), item.clone()]
                                || *result != accumulator
                            {
                                return None;
                            }
                            accumulator
                        }
                    }
                };
                state.stack.push(produced);
            }
            Op::Return => {
                if state.stack.pop()? != function.result || !state.stack.is_empty() {
                    return None;
                }
            }
            Op::Print | Op::PrintErr => {
                let printed_type = state.stack.pop()?;
                if matches!(op, Op::Print) {
                    native_print_kind(&printed_type, records)?;
                    // Compiling straight-line text output costs more than running it once.
                    if printed_type == Type::Text && !function_has_backward_jump(function) {
                        return None;
                    }
                } else if printed_type != Type::Text {
                    return None;
                }
            }
            Op::ListSetLocal(slot) => {
                let value = state.stack.pop()?;
                if state.stack.pop()? != Type::Int {
                    return None;
                }
                let list_type = state.locals.get(*slot)?.as_ref()?;
                if !matches!(list_type, Type::List(item) if **item == value
                    && (is_native_item(item)
                        || is_kept_item(item)
                        || (takes_rows && collections::is_row_or_rows(item))))
                {
                    return None;
                }
            }
            Op::ListPushLocal(slot) => {
                let value = state.stack.pop()?;
                let list_type = state.locals.get(*slot)?.as_ref()?;
                if !matches!(list_type, Type::List(item) if **item == value
                    && (matches!(
                        value,
                        Type::Int
                            | Type::Float64
                            | Type::Bool
                            | Type::Text
                            | Type::Bytes
                            | Type::Array(_)
                            | Type::Map(_)
                    ) || collections::is_row_or_rows(&value)
                        || layout_record_index(&value, records).is_some()
                        || native_value_record(&value, records)))
                {
                    return None;
                }
            }
            Op::CollectionLocal(guion_model::CollectionFunction::TakeItem, slot) => {
                if state.stack.pop()? != Type::Int {
                    return None;
                }
                let list_type = state.locals.get(*slot)?.as_ref()?;
                if !collections::is_rows(list_type) || *slot < function.parameters.len() {
                    return None;
                }
                // Straight into the local that holds it while it is updated.
                if !matches!(function.code.get(ip + 1).map(|next| &next.op),
                    Some(Op::Store(taken)) if taken_rows.get(*taken) == Some(&true))
                {
                    return None;
                }
                let Type::List(row) = list_type else {
                    return None;
                };
                let row = (**row).clone();
                state.stack.push(row);
            }
            Op::CollectionLocal(function, slot) if *function == paths::READ_RECORD => {
                if state.stack.pop()? != Type::Int {
                    return None;
                }
                let Type::List(item) = state.locals.get(*slot)?.as_ref()? else {
                    return None;
                };
                let Type::Record(name) = &**item else {
                    return None;
                };
                let record = records.iter().position(|record| record.name == *name)?;
                if collections::record_may_hold_a_list(record, records) {
                    return None;
                }
                let record = (**item).clone();
                state.stack.push(record);
            }
            Op::Collection(changed) | Op::CollectionLocal(changed, _) => {
                let start = state.stack.len().checked_sub(stack_effect(op)?.0)?;
                let mut operands = state.stack.split_off(start);
                if let Op::CollectionLocal(_, slot) = op {
                    operands.insert(0, state.locals.get(*slot)?.clone()?);
                }
                let result = collections::collection_type(*changed, &operands, records)?;
                if matches!(op, Op::Collection(_)) {
                    state.stack.push(result);
                }
            }
            _ => return None,
        }

        let mut successors = Vec::with_capacity(2);
        match op {
            Op::Return => {}
            Op::Jump(target) => successors.push(*target),
            Op::JumpIfFalse(target) => {
                successors.push(*target);
                successors.push(ip + 1);
            }
            _ => successors.push(ip + 1),
        }
        for successor in successors {
            if successor >= function.code.len() {
                return None;
            }
            match &mut states[successor] {
                None => {
                    states[successor] = Some(ReachedTypes {
                        stack: Rc::new(state.stack.clone()),
                        locals: Rc::clone(&state.locals),
                    });
                    pending.push_back(successor);
                }
                Some(existing) => {
                    if *existing.stack != state.stack {
                        *blocking_ip = Some(successor);
                        return None;
                    }
                    // A local the ways in disagree on has no type here.
                    let differs =
                        |(old, new): (&Option<Type>, &Option<Type>)| old.is_some() && old != new;
                    if existing.locals.iter().zip(state.locals.iter()).any(differs) {
                        for (old, new) in Rc::make_mut(&mut existing.locals)
                            .iter_mut()
                            .zip(state.locals.iter())
                        {
                            if old.is_some() && old != new {
                                *old = None;
                            }
                        }
                        pending.push_back(successor);
                    }
                }
            }
        }
    }
    // A list handle can be shared by a record made earlier in the function: an update in place
    // of a list local is not made across a record literal that can hold a list of its type.
    if records_before_update {
        if let Some(blocker) = record_holds_updated_list(function, records, &locals_at_ip) {
            *blocking_ip = Some(blocker);
            return None;
        }
    }
    // An update of a list of texts or records looks at who holds the list as a push does.
    for (ip, instruction) in function.code.iter().enumerate() {
        let Op::ListSetLocal(slot) = instruction.op else {
            continue;
        };
        let kept = stack_at_ip
            .get(ip)
            .and_then(Option::as_ref)
            .and_then(|stack| stack.last())
            .is_some_and(is_kept_item);
        // Who holds a row taken out of a list was found when it was taken.
        let taken = taken_rows.get(slot) == Some(&true);
        // A list of texts is looked at where its holders are counted at run time.
        let counted = stack_at_ip
            .get(ip)
            .and_then(Option::as_ref)
            .and_then(|stack| stack.last())
            .is_some_and(|ty| *ty == Type::Text)
            && counted_list_set_local(function, functions, slot);
        if kept
            && !taken
            && !counted
            && !is_followed(slot)
            && !list_local_is_exclusive_in(function, functions, slot)
        {
            *blocking_ip = Some(ip);
            return None;
        }
    }
    // A push to a list local whose holders are counted at run time (`counted_list_push_local`)
    // or a set of an item of one is made in machine code for lists of `Int`, `Bool`, `Float64`
    // and `Text`: the arena makes their copies as the interpreter makes them.
    if !followed_lists.is_empty() {
        for (ip, instruction) in function.code.iter().enumerate() {
            let Some(slot) = collections::list_update_slot(&instruction.op) else {
                continue;
            };
            let followed = locals_at_ip
                .get(ip)
                .and_then(Option::as_ref)
                .is_none_or(|locals| {
                    matches!(locals.get(slot), Some(Some(ty)) if collections::is_followed_list(ty))
                });
            if is_followed(slot)
                && !followed
                && !takes_from[slot]
                && !list_local_is_exclusive_in(function, functions, slot)
            {
                *blocking_ip = Some(ip);
                return None;
            }
        }
    }
    for (ip, instruction) in function.code.iter().enumerate() {
        if let Op::ListPushLocal(slot) | Op::ListSetLocal(slot) = instruction.op {
            let counted = if matches!(instruction.op, Op::ListSetLocal(_)) {
                counted_list_set_local(function, functions, slot)
            } else {
                !taken_rows[slot]
                    && !takes_from[slot]
                    && !is_followed(slot)
                    && !list_local_is_exclusive_in(function, functions, slot)
            };
            let item_ok = stack_at_ip
                .get(ip)
                .and_then(Option::as_ref)
                .and_then(|stack| stack.last())
                .is_some_and(counted_list_item);
            if counted && !item_ok {
                *blocking_ip = Some(ip);
                return None;
            }
        }
    }
    let states = NativeTypeStates {
        stored: StoredLocals::of(function),
        stack_at_ip,
        locals_at_ip,
        compares_lists: takes_rows || !followed_lists.is_empty(),
    };
    if takes_rows {
        if let Some(blocker) = collections::rows_blocker(function, functions, records, &states) {
            *blocking_ip = Some(blocker);
            return None;
        }
    }
    *blocking_ip = None;
    Some(states)
}

fn continuation_tag(ty: &Type, records: &[guion_model::RecordDefinition]) -> i64 {
    match ty {
        Type::Unit => 0,
        Type::Int => NATIVE_BRIDGE_TAG_INT,
        Type::Float64 => NATIVE_BRIDGE_TAG_FLOAT,
        Type::Bool => NATIVE_BRIDGE_TAG_BOOL,
        Type::List(item) if matches!(**item, Type::Int | Type::Float64 | Type::Bool) => -1,
        Type::Record(name)
            if records
                .iter()
                .find(|record| record.name == *name)
                .is_some_and(|record| native_record_has_native_layout(record, records)) =>
        {
            -1
        }
        _ => NATIVE_BRIDGE_TAG_HANDLE,
    }
}

fn live_local_slots_at_ip(function: &Function) -> Vec<Vec<usize>> {
    let instruction_count = function.code.len();
    let mut live_in = vec![vec![false; function.local_count]; instruction_count];
    loop {
        let mut changed = false;
        for ip in (0..instruction_count).rev() {
            let instruction = &function.code[ip];
            let mut live_out = vec![false; function.local_count];
            let mut merge_successor = |successor: usize| {
                if let Some(successor_live) = live_in.get(successor) {
                    for (out, live) in live_out.iter_mut().zip(successor_live) {
                        *out |= *live;
                    }
                }
            };
            match &instruction.op {
                Op::Return => {}
                Op::Jump(target) => merge_successor(*target),
                Op::JumpIfFalse(target) => {
                    merge_successor(*target);
                    merge_successor(ip + 1);
                }
                _ => merge_successor(ip + 1),
            }

            let mut uses = vec![false; function.local_count];
            let mut defines = vec![false; function.local_count];
            match instruction.op {
                Op::Load(slot) => uses[slot] = true,
                Op::Store(slot) => defines[slot] = true,
                Op::ListSetLocal(slot)
                | Op::ArraySetLocal(slot)
                | Op::ListPushLocal(slot)
                | Op::JsonPushLocal(slot)
                | Op::JsonSetLocal(slot)
                | Op::CollectionLocal(_, slot) => {
                    uses[slot] = true;
                    defines[slot] = true;
                }
                _ => {}
            }
            for slot in 0..function.local_count {
                let next = uses[slot] || (live_out[slot] && !defines[slot]);
                if live_in[ip][slot] != next {
                    live_in[ip][slot] = next;
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
    live_in
        .into_iter()
        .map(|slots| {
            slots
                .into_iter()
                .enumerate()
                .filter_map(|(slot, live)| live.then_some(slot))
                .collect()
        })
        .collect()
}

/// Which locals a store may have given a value by the time an instruction runs: a loop around it
/// has run the stores after it too, on the turns before. Worked out once for the whole function.
struct StoredLocals {
    /// Where each local is first stored to.
    first_store: Vec<usize>,
    /// For each instruction, the end of what may have run before it.
    run_before: Vec<usize>,
}

impl StoredLocals {
    fn of(function: &Function) -> Self {
        let mut first_store = vec![usize::MAX; function.local_count];
        // The last jump back to each instruction.
        let mut jumped_from = vec![0; function.code.len()];
        for (at, instruction) in function.code.iter().enumerate() {
            match instruction.op {
                Op::Store(slot) => first_store[slot] = first_store[slot].min(at),
                Op::Jump(target) | Op::JumpIfFalse(target) if target <= at => {
                    jumped_from[target] = at;
                }
                _ => {}
            }
        }
        let mut last = 0;
        let run_before = jumped_from
            .iter()
            .enumerate()
            .map(|(ip, from)| {
                last = last.max(*from);
                last.max(ip)
            })
            .collect();
        Self {
            first_store,
            run_before,
        }
    }

    fn may_hold(&self, slot: usize, ip: usize) -> bool {
        self.first_store[slot] < self.run_before.get(ip).copied().unwrap_or(usize::MAX)
    }
}

fn continuation_local_tags(
    function: &Function,
    type_states: &NativeTypeStates,
    ip: usize,
    records: &[guion_model::RecordDefinition],
) -> Vec<i64> {
    let Some(locals) = type_states.locals_at_ip.get(ip).and_then(Option::as_ref) else {
        return vec![-1; function.local_count];
    };
    locals
        .iter()
        .enumerate()
        .map(|(slot, ty)| match ty {
            // Each name would be handed its own copy of the list, and the interpreter would find one
            // holder where there are two: it runs the whole call instead.
            Some(ty)
                if type_states.compares_lists
                    && (collections::is_followed_list(ty) || collections::is_rows(ty)) =>
            {
                -1
            }
            Some(ty) => continuation_tag(ty, records),
            None if slot >= function.parameters.len() && !type_states.stored.may_hold(slot, ip) => {
                0
            }
            None => -1,
        })
        .collect()
}

fn continuation_stack_tags(
    type_states: &NativeTypeStates,
    ip: usize,
    stack_count: usize,
    records: &[guion_model::RecordDefinition],
) -> Vec<i64> {
    let Some(stack) = type_states.stack_at_ip.get(ip).and_then(Option::as_ref) else {
        return vec![-1; stack_count];
    };
    stack
        .iter()
        .take(stack_count)
        .map(|ty| continuation_tag(ty, records))
        .collect()
}

fn instruction_requires_native_value_bridge(instruction: &guion_model::Instruction) -> bool {
    match &instruction.op {
        // MakeRecord and GetField each have operation-specific callbacks that
        // preserve value cloning and guest allocation accounting for mixed records.
        Op::MakeRecord(_, _)
        | Op::MakeMap(_)
        | Op::GetField(_, _)
        | Op::Equal
        | Op::NotEqual
        | Op::PrintErr
        | Op::MakeTypedMap(_)
        | Op::JsonArray
        | Op::MapKeys
        | Op::JsonIndex
        | Op::TextChars
        | Op::JsonGet
        | Op::JsonStringify
        | Op::Add
        | Op::JsonObject
        | Op::Index
        | Op::MapSet
        | Op::JsonInt
        | Op::MapHas
        | Op::JsonText
        | Op::FileOpenLines
        | Op::FileClose
        | Op::TextCollapseWhitespace
        | Op::TimeParseTimestamp
        | Op::TimeFormatUtc
        | Op::Frames(_)
        | Op::Xml(_)
        | Op::Charset(_)
        | Op::JsonTryGetText
        | Op::JsonTryGetInt
        | Op::TextParseInt
        | Op::TextParseFloat
        | Op::Fs(_)
        | Op::Codec(_)
        | Op::JsonNull
        | Op::BytesFromText
        | Op::BytesJoin
        | Op::BytesFromInts
        | Op::Regex(_)
        | Op::MapGetOption
        | Op::FileErrorCode
        | Op::FileErrorMessage
        | Op::FileErrorLine
        | Op::FileErrorColumn
        | Op::TextSlice
        | Op::TextFind
        | Op::TextSplit
        | Op::TextReplace
        | Op::TextTrim
        | Op::NumberToText
        | Op::Show(_)
        | Op::Format(_)
        | Op::TextLower
        | Op::TextUpper
        | Op::TextJoin
        | Op::Array(_, _)
        | Op::List(_)
        | Op::Collection(_)
        | Op::CollectionLocal(_, _)
        | Op::Length => false,
        Op::JsonSetLocal(_) => false,
        Op::JsonPushLocal(_) => false,
        Op::ArraySetLocal(_) => false,
        Op::Args
        | Op::FileNextLine
        | Op::JsonParse
        | Op::JsonTryGet
        | Op::JsonTryText
        | Op::JsonTryInt => false,
        _ => native_bridge_operation(&instruction.op).is_some(),
    }
}

fn function_requires_native_value_bridge(function: &Function) -> bool {
    function
        .code
        .iter()
        .any(instruction_requires_native_value_bridge)
}

fn functions_reaching_native_host_callbacks(artifact: &Artifact) -> Vec<bool> {
    let values = function_value_signatures(&artifact.functions);
    let mut reaches_callback = vec![false; artifact.functions.len()];
    let mut callers = vec![Vec::new(); artifact.functions.len()];
    let mut pending = VecDeque::new();
    for (caller, function) in artifact.functions.iter().enumerate() {
        for (ip, instruction) in function.code.iter().enumerate() {
            if matches!(
                instruction.op,
                Op::JsonParse
                    | Op::JsonTryGet
                    | Op::JsonTryGetText
                    | Op::JsonTryGetInt
                    | Op::Xml(_)
                    | Op::Charset(_)
                    | Op::JsonTryText
                    | Op::JsonTryInt
                    | Op::FileNextLine
            ) && !reaches_callback[caller]
            {
                reaches_callback[caller] = true;
                pending.push_back(caller);
            }
            match &instruction.op {
                Op::Call(target, _) => {
                    if let Some(target_callers) = callers.get_mut(*target) {
                        target_callers.push(caller);
                    }
                }
                Op::CallFn(argc) => {
                    for target in function_value_call_targets(
                        function,
                        &artifact.functions,
                        &values,
                        ip,
                        *argc,
                    ) {
                        callers[target].push(caller);
                    }
                }
                _ => {}
            }
        }
    }

    while let Some(callee) = pending.pop_front() {
        for caller in &callers[callee] {
            if !reaches_callback[*caller] {
                reaches_callback[*caller] = true;
                pending.push_back(*caller);
            }
        }
    }
    reaches_callback
}

/// For each function, which instructions leave a new arena handle behind: the listed host
/// operations, plus bridged operations whose result is a handle (a record that is not a block
/// of scalars, a handle-typed field, a map, concatenated text, a handle-typed index result).
fn native_arena_allocation_sites(artifact: &Artifact) -> Rc<Vec<Vec<bool>>> {
    native_arena_allocation_sites_with(artifact, false)
}

/// The allocation sites a loop safepoint cares about: the sites above, and with `lists` every
/// instruction that makes a list of its own (a literal, a copy, a higher-order or toolkit result),
/// whose descriptor and buffer stay in the arena until a safepoint retires them. Functions that
/// cannot be given safepoints are not held to these (they have always kept such lists for the
/// call), so only the sites above decide whether a loop is refused.
fn native_arena_allocation_sites_with(artifact: &Artifact, lists: bool) -> Rc<Vec<Vec<bool>>> {
    let key = (artifact.functions.as_ptr() as usize, lists);
    if let Some(known) = ANALYSIS.with(|analysis| analysis.borrow().sites.get(&key).cloned()) {
        return known;
    }
    let keeps = keeps_analyses();
    let sites = Rc::new(find_arena_allocation_sites(artifact, lists));
    if keeps {
        ANALYSIS.with(|analysis| analysis.borrow_mut().sites.insert(key, sites.clone()));
    }
    sites
}

fn find_arena_allocation_sites(artifact: &Artifact, lists: bool) -> Vec<Vec<bool>> {
    artifact
        .functions
        .iter()
        .map(|function| {
            let mut blocking_ip = None;
            let type_states = infer_native_types(
                function,
                &artifact.functions,
                &artifact.records,
                &mut blocking_ip,
            );
            let result_is_handle = |ip: usize| {
                type_states
                    .as_ref()
                    .and_then(|states| states.stack_at_ip.get(ip + 1))
                    .and_then(Option::as_ref)
                    .and_then(|stack| stack.last())
                    .is_some_and(|ty| {
                        continuation_tag(ty, &artifact.records) == NATIVE_BRIDGE_TAG_HANDLE
                    })
            };
            let copied_updates = collections::copied_updates(function, &artifact.functions);
            function
                .code
                .iter()
                .enumerate()
                .map(|(ip, instruction)| {
                    let op = &instruction.op;
                    instruction_may_allocate_native_arena_value(op)
                        || (lists
                            && matches!(
                                op,
                                Op::MakeList(_)
                                    | Op::MakeTypedList(_)
                                    | Op::ListSet
                                    | Op::ListPush
                                    | Op::List(_)
                                    | Op::HigherOrder(_)
                                    | Op::SortBy(_)
                                    | Op::SortByKey(_)
                                    | Op::SortByIntKey(_)
                                    | Op::MergeSortedByIntKey(_)
                                    | Op::SortNatural
                                    | Op::ParallelMap(_)
                                    | Op::Collection(_)
                            )
                            && type_states
                                .as_ref()
                                .and_then(|states| states.stack_at_ip.get(ip + 1))
                                .and_then(Option::as_ref)
                                .and_then(|stack| stack.last())
                                .is_some_and(|ty| matches!(ty, Type::List(_))))
                        || match op {
                            Op::Constant(constant) => {
                                lists
                                    && matches!(constant.ty, Type::List(_))
                                    && constant_list_may_be_copied(function, ip)
                            }
                            Op::MakeRecord(record_index, _) => {
                                artifact.records.get(*record_index).is_some_and(|record| {
                                    !native_record_has_native_layout(record, &artifact.records)
                                })
                            }
                            Op::MakeMap(_) | Op::MakeTypedMap(_) | Op::MapKeys | Op::MapSet => true,
                            Op::Collection(_) => result_is_handle(ip),
                            // What the update of a value something else holds copies stays until
                            // a safepoint.
                            Op::CollectionLocal(function, _) => {
                                collections::updates_value(*function) || lists
                            }
                            Op::ListSetLocal(slot) | Op::ListPushLocal(slot) => {
                                lists
                                    && (copied_updates[*slot]
                                        // The list keeps a copy of the record's words, and the
                                        // one it replaces stays until a safepoint.
                                        || (matches!(op, Op::ListSetLocal(_))
                                            && type_states
                                                .as_ref()
                                                .and_then(|states| states.stack_at_ip.get(ip))
                                                .and_then(Option::as_ref)
                                                .and_then(|stack| stack.last())
                                                .is_some_and(|ty| matches!(ty, Type::Record(_)))))
                            }
                            // A closure is an arena handle; a function that captures nothing is
                            // a word.
                            Op::MakeClosure(_, _) => true,
                            Op::Array(_, _) | Op::List(_) | Op::HigherOrder(_) => {
                                result_is_handle(ip)
                            }
                            // The updated array is a new handle.
                            Op::ArraySetLocal(_) => true,
                            Op::SortBy(_)
                            | Op::SortByKey(_)
                            | Op::SortByIntKey(_)
                            | Op::MergeSortedByIntKey(_)
                            | Op::SortNatural
                            | Op::ParallelMap(_) => result_is_handle(ip),
                            Op::GetField(_, _) | Op::Add => result_is_handle(ip),
                            // Indexing a list hands back a handle the list already holds;
                            // only a map lookup goes through the bridge and allocates one.
                            Op::Index => {
                                result_is_handle(ip)
                                    && type_states
                                        .as_ref()
                                        .and_then(|states| states.stack_at_ip.get(ip))
                                        .and_then(Option::as_ref)
                                        .and_then(|stack| {
                                            stack.len().checked_sub(2).map(|at| &stack[at])
                                        })
                                        .is_some_and(|ty| matches!(ty, Type::Map(_)))
                            }
                            _ => false,
                        }
                })
                .collect()
        })
        .collect()
}

/// For each function, which instructions print.
fn print_sites(artifact: &Artifact) -> Vec<Vec<bool>> {
    artifact
        .functions
        .iter()
        .map(|function| {
            function
                .code
                .iter()
                .map(|instruction| matches!(instruction.op, Op::Print | Op::PrintErr))
                .collect()
        })
        .collect()
}

fn functions_reaching_native_arena_allocations(
    artifact: &Artifact,
    sites: &[Vec<bool>],
) -> Vec<bool> {
    let value_targets = function_value_targets(&artifact.functions);
    let values = function_value_signatures(&artifact.functions);
    let mut reaches_allocation = vec![false; artifact.functions.len()];
    let mut callers = vec![Vec::new(); artifact.functions.len()];
    let mut pending = VecDeque::new();
    for (caller, function) in artifact.functions.iter().enumerate() {
        if sites[caller].iter().any(|site| *site) {
            reaches_allocation[caller] = true;
            pending.push_back(caller);
        }
        for (ip, instruction) in function.code.iter().enumerate() {
            match &instruction.op {
                Op::Call(target, _) => {
                    if let Some(target_callers) = callers.get_mut(*target) {
                        target_callers.push(caller);
                    }
                }
                // A call through a function value reaches the functions a value of its type is
                // made from.
                Op::CallFn(argc) => {
                    for target in function_value_call_targets(
                        function,
                        &artifact.functions,
                        &values,
                        ip,
                        *argc,
                    ) {
                        callers[target].push(caller);
                    }
                }
                _ => {}
            }
        }
    }

    while let Some(callee) = pending.pop_front() {
        for caller in &callers[callee] {
            if !reaches_allocation[*caller] {
                reaches_allocation[*caller] = true;
                pending.push_back(*caller);
            }
        }
    }
    // The entry after the last function: whether a call through a function value can reach an
    // allocation, that is, whether any function a function value is made from does.
    let value_call_allocates = value_targets
        .iter()
        .any(|target| reaches_allocation[*target]);
    reaches_allocation.push(value_call_allocates);
    reaches_allocation
}

fn safepoint_type_ok(ty: &Type) -> bool {
    match ty {
        Type::Int
        | Type::Float64
        | Type::Bool
        | Type::Unit
        | Type::Text
        | Type::Bytes
        | Type::Json
        | Type::JsonError
        | Type::FileError
        | Type::HttpError
        | Type::NativeResource(_) => true,
        Type::Map(_) => true,
        Type::Fn(_, _) => true,
        // A record that is not a block of words and an array are held by the arena as values, and
        // are stored again from the interpreter's value.
        Type::Record(_) | Type::Array(_) => true,
        // A list inside an Option or Result is not carried over, so a loop that keeps one live has
        // no safepoint. Lists of rows are (`loop_safepoint_roots`).
        // A list of arrays is a handle list of array handles, stored again from the arrays.
        Type::List(item) => matches!(**item, Type::Array(_)),
        Type::Option(inner) => {
            if matches!(**inner, Type::List(_)) {
                native_adoptable_list(inner)
            } else {
                safepoint_type_ok(inner)
            }
        }
        Type::Result(ok, error) => {
            (if matches!(**ok, Type::List(_)) {
                native_adoptable_list(ok)
            } else {
                safepoint_type_ok(ok)
            }) && safepoint_type_ok(error)
                && !matches!(**error, Type::List(_))
        }
        _ => false,
    }
}

/// Live handle-tagged locals that must survive an arena reset at this backedge. The error says
/// which value the arena cannot evacuate and re-encode.
///
/// A local whose value is compared to tell who holds a list, map or set (see
/// `collections::compared_locals`) is a root wherever the function is: it holds its value until
/// a store replaces it, and a handle left behind could come to name a later list.
fn loop_safepoint_roots(
    function: &Function,
    functions: &[Function],
    type_states: &NativeTypeStates,
    live_locals_at_ip: &[Vec<usize>],
    records: &[guion_model::RecordDefinition],
    ip: usize,
    target: usize,
) -> Result<Vec<usize>, String> {
    let unknown = || "native type inference has no state for the loop".to_owned();
    if !type_states
        .stack_at_ip
        .get(ip)
        .and_then(Option::as_ref)
        .ok_or_else(unknown)?
        .is_empty()
    {
        return Err("the loop turns with a value on the operand stack".to_owned());
    }
    let locals = type_states
        .locals_at_ip
        .get(target)
        .and_then(Option::as_ref)
        .ok_or_else(unknown)?;
    let mut roots = Vec::new();
    let compared = collections::compared_locals(function, functions, type_states, records);
    for slot in live_locals_at_ip.get(target).ok_or_else(unknown)? {
        let ty = locals
            .get(*slot)
            .and_then(Option::as_ref)
            .ok_or_else(unknown)?;
        match ty {
            Type::Int | Type::Float64 | Type::Bool | Type::Unit => {}
            // A text list is stored again from its items with the room it had, which is what the
            // appends to it are charged by.
            Type::List(item) if **item == Type::Text => roots.push(*slot),
            // A list of records is a handle list of record handles, stored again from them.
            // A list of records that are not blocks of words is held as values and stored again
            // from them; so is a list of maps. A list of records of scalars keeps its records as one block, copied in
            // one piece and registered once for the whole list.
            // A list of `Bytes` is held and stored again the same way.
            Type::List(item) if matches!(&**item, Type::Record(_) | Type::Map(_) | Type::Bytes) => {
                roots.push(*slot)
            }
            Type::List(item) if matches!(**item, Type::Int | Type::Float64 | Type::Bool) => {
                roots.push(*slot)
            }
            // A list of rows, or of lists of rows: a handle list of descriptors, which stay where
            // they are.
            ty if collections::is_rows(ty) => roots.push(*slot),
            // A record of scalars is a block of words, copied over as one.
            ty if scalar_record_index(ty, records).is_some() => roots.push(*slot),
            // A record that holds lists of scalars too is carried over as its value.
            ty if layout_record_index(ty, records).is_some() => roots.push(*slot),
            ty if safepoint_type_ok(ty)
                && continuation_tag(ty, records) == NATIVE_BRIDGE_TAG_HANDLE =>
            {
                roots.push(*slot)
            }
            other => {
                return Err(format!(
                    "a live value of type {other:?} cannot be carried across the loop"
                ))
            }
        }
    }
    for (slot, compared) in compared.into_iter().enumerate() {
        if compared && !roots.contains(&slot) {
            roots.push(slot);
        }
    }
    Ok(roots)
}

/// Which functions something calls, directly or as a function value. Such a function runs on an
/// arena that its callers' frames share.
fn functions_with_callers(artifact: &Artifact) -> Vec<bool> {
    let mut has_caller = vec![false; artifact.functions.len()];
    for (caller, function) in artifact.functions.iter().enumerate() {
        for instruction in &function.code {
            // A function made into a value is called from inside another function's machine
            // code, on that function's arena.
            if let Op::MakeFn(target) | Op::MakeClosure(target, _) = &instruction.op {
                if let Some(called) = has_caller.get_mut(*target) {
                    *called = true;
                }
            }
            if let Op::Call(target, _) = &instruction.op {
                if *target != caller {
                    if let Some(called) = has_caller.get_mut(*target) {
                        *called = true;
                    }
                }
            }
        }
    }
    has_caller
}

/// Functions with loop safepoints that something calls: they take an `ArenaMark` when they start.
fn frame_mark_functions(artifact: &Artifact) -> Vec<bool> {
    let has_caller = functions_with_callers(artifact);
    loop_safepoint_functions(artifact)
        .into_iter()
        .zip(has_caller)
        .map(|(safepoint, called)| safepoint && called)
        .collect()
}

/// What stands between a function's allocating loop and loop safepoints.
enum LoopSafepoints {
    /// The function has no loop that allocates arena values: nothing needs retiring.
    NotNeeded,
    /// Every allocating loop retires dead handles at its backedge.
    Ready,
    /// The function has an allocating loop that cannot, and why.
    Blocked(String),
}

/// Functions whose allocating loops can retire arena handles at each backedge: not recursive,
/// every backedge is an unconditional `Jump` with an empty operand stack, and every live local can
/// be evacuated. A function something calls retires only what it made itself, past the mark it took
/// when it started (see `ArenaMark`); the handles its callers hold stay where they are.
fn loop_safepoint_status(artifact: &Artifact) -> Rc<Vec<LoopSafepoints>> {
    let key = artifact.functions.as_ptr() as usize;
    if let Some(known) = ANALYSIS.with(|analysis| analysis.borrow().safepoints.get(&key).cloned()) {
        return known;
    }
    let keeps = keeps_analyses();
    let status = Rc::new(find_loop_safepoint_status(artifact));
    if keeps {
        ANALYSIS.with(|analysis| analysis.borrow_mut().safepoints.insert(key, status.clone()));
    }
    status
}

fn find_loop_safepoint_status(artifact: &Artifact) -> Vec<LoopSafepoints> {
    let recursive = recursive_functions(&artifact.functions);
    let sites = native_arena_allocation_sites_with(artifact, true);
    let reaches_allocation = functions_reaching_native_arena_allocations(artifact, &sites);
    artifact
        .functions
        .iter()
        .enumerate()
        .map(|(index, function)| {
            if function_loop_backedge_with_arena_allocation(
                function,
                &artifact.functions,
                &sites[index],
                &reaches_allocation,
            )
            .is_none()
            {
                return LoopSafepoints::NotNeeded;
            }
            if recursive[index] {
                return LoopSafepoints::Blocked("the function is recursive".to_owned());
            }
            let mut blocking_ip = None;
            let Some(type_states) = infer_native_types(
                function,
                &artifact.functions,
                &artifact.records,
                &mut blocking_ip,
            ) else {
                let mut reason = "native type inference cannot follow the function".to_owned();
                if let Some(instruction) = blocking_ip.and_then(|ip| function.code.get(ip)) {
                    reason.push_str(&format!(
                        " past bytecode instruction {}: {:?}",
                        blocking_ip.unwrap_or(0),
                        instruction.op
                    ));
                }
                return LoopSafepoints::Blocked(reason);
            };
            let live = live_local_slots_at_ip(function);
            let depths = stack_depths(function);
            for ip in 0..function.code.len() {
                // A jump nothing reaches (the end of a loop body that always returns or
                // continues) is never run, and machine code has none for it.
                if depths
                    .as_ref()
                    .is_some_and(|depths| depths.get(ip).is_some_and(Option::is_none))
                {
                    continue;
                }
                if !loop_backedge_allocates_arena_values(
                    function,
                    &artifact.functions,
                    &sites[index],
                    &reaches_allocation,
                    ip,
                ) {
                    continue;
                }
                let Op::Jump(target) = &function.code[ip].op else {
                    return LoopSafepoints::Blocked(format!(
                        "the loop at bytecode instruction {ip} is not an unconditional backward jump"
                    ));
                };
                if let Err(blocker) = loop_safepoint_roots(
                    function,
                    &artifact.functions,
                    &type_states,
                    &live,
                    &artifact.records,
                    ip,
                    *target,
                ) {
                    return LoopSafepoints::Blocked(format!(
                        "the loop at bytecode instruction {ip}: {blocker}"
                    ));
                }
            }
            LoopSafepoints::Ready
        })
        .collect()
}

fn loop_safepoint_functions(artifact: &Artifact) -> Vec<bool> {
    loop_safepoint_status(artifact)
        .iter()
        .map(|status| matches!(status, LoopSafepoints::Ready))
        .collect()
}

fn instruction_may_allocate_native_arena_value(op: &Op) -> bool {
    matches!(
        op,
        Op::Args
            | Op::ArgsFrom
            | Op::FileOpenLines
            | Op::FileNextLine
            | Op::JsonParse
            | Op::JsonStringify
            | Op::JsonNull
            | Op::JsonBool
            | Op::JsonInt
            | Op::JsonFloat
            | Op::JsonText
            | Op::JsonArray
            | Op::JsonObject
            | Op::JsonPush
            | Op::JsonSet
            | Op::JsonGet
            | Op::JsonIndex
            | Op::JsonAsFloat
            | Op::JsonAsText
            | Op::JsonAsInt
            | Op::JsonAsBool
            | Op::JsonIntColumn
            | Op::JsonTextCategories
            | Op::JsonAsIntList
            | Op::JsonProjectColumns
            | Op::JsonTextCategoriesValues
            | Op::JsonPushLocal(_)
            | Op::JsonSetLocal(_)
            | Op::JsonErrorMessage
            | Op::JsonErrorLine
            | Op::JsonErrorColumn
            | Op::JsonErrorCode
            | Op::TextChars
            | Op::TextCollapseWhitespace
            | Op::TextSlice
            | Op::TextSplit
            | Op::TextReplace
            | Op::TextTrim
            | Op::NumberToText
            | Op::Show(_)
            | Op::Format(_)
            | Op::TextLower
            | Op::TextUpper
            | Op::TextJoin
            | Op::TimeParseTimestamp
            | Op::TimeFormatUtc
            | Op::Frames(_)
            | Op::Xml(_)
            | Op::Charset(_)
            | Op::JsonTryGetText
            | Op::JsonTryGetInt
            | Op::TextParseInt
            | Op::TextParseFloat
            | Op::Fs(_)
            | Op::BytesFromText
            | Op::BytesJoin
            | Op::BytesFromInts
            | Op::Regex(_)
            | Op::MapGetOption
            | Op::FileErrorCode
            | Op::FileErrorMessage
            | Op::JsonTryGet
            | Op::JsonTryText
            | Op::JsonTryInt
    )
}

/// The deepest call-depth limit at which recursive native calls run on the thread's own stack.
/// A native call uses the machine stack, which the VM's heap frames do not, so under a higher
/// limit they run on a stack sized from the limit (`machine_stack`); a target that cannot switch
/// stacks keeps recursion on the VM.
const MAX_NATIVE_RECURSION_DEPTH: usize = 256;

/// Digits an `i64` word can hold in every case (`i64::MAX` has 19). Under a smaller
/// `max_integer_digits` a word result can already be over the limit, so machine code is not used.
const NATIVE_WORD_DIGITS: usize = 19;

fn native_eligibility_report(
    artifact: &Artifact,
    native_value_bridge_enabled: bool,
    limits: &guion_vm_core::VmLimits,
    updates: &[paths::PathUpdates],
) -> (Vec<bool>, Vec<Option<NativeFunctionRejectionProfile>>) {
    let call_depth_limit = limits.call_depth_limit;
    let max_integer_digits = limits.max_integer_digits;
    let recursive = recursive_functions(&artifact.functions);
    let allocation_sites = native_arena_allocation_sites(artifact);
    let reaches_native_arena_allocation =
        functions_reaching_native_arena_allocations(artifact, &allocation_sites);
    let safepoint_status = loop_safepoint_status(artifact);
    let native_list_mutator: Vec<_> = artifact
        .functions
        .iter()
        .map(|function| {
            function
                .code
                .iter()
                .any(|instruction| match instruction.op {
                    // A callee that appends to a list local of its own (`ListPushLocal`) is proven
                    // to own it (see `list_local_is_exclusive`), so calling it is safe. So is one
                    // whose `set xs[i] = v` is decided at run time from the mark its caller sets
                    // on a list it still holds (`counted_list_set_local`).
                    Op::ListSetLocal(slot) => {
                        !counted_list_set_local(function, &artifact.functions, slot)
                    }
                    Op::JsonPushLocal(_) => true,
                    _ => false,
                })
        })
        .collect();
    let (value_users, value_bound) = value_bound_functions(&artifact.functions);
    let value_targets = function_value_targets(&artifact.functions);
    let mut rejected: Vec<Option<NativeFunctionRejectionProfile>> = artifact
        .functions
        .iter()
        .enumerate()
        .map(|(index, function)| {
            if max_integer_digits < NATIVE_WORD_DIGITS {
                return Some(NativeFunctionRejectionProfile {
                    name: function.name.clone(),
                    reason_code: "integer_digit_limit".into(),
                    reason: format!(
                        "machine code does arithmetic in 64-bit words and does not check the integer digit limit, which is {max_integer_digits}; with a limit below {NATIVE_WORD_DIGITS} digits the interpreter runs the program so every result is checked"
                    ),
                    blocking_instruction: None,
                    blocking_callee: None,
                });
            }
            if let Some(ip) = function.code.iter().position(|instruction| {
                matches!(&instruction.op, Op::Constant(constant)
                    if !guion_vm_core::constant_within_limits(constant, limits))
            }) {
                return Some(NativeFunctionRejectionProfile {
                    name: function.name.clone(),
                    reason_code: "constant_past_limit".into(),
                    reason: "a constant is larger than the runtime's limits allow; the interpreter raises the error".into(),
                    blocking_instruction: Some(format!("bytecode instruction {ip}")),
                    blocking_callee: None,
                });
            }
            if recursive[index]
                && call_depth_limit > MAX_NATIVE_RECURSION_DEPTH
                && !machine_stack::SUPPORTED
            {
                return Some(NativeFunctionRejectionProfile {
                    name: function.name.clone(),
                    reason_code: "recursive_function".into(),
                    reason: format!(
                        "on this target recursive functions are compiled natively only when the call depth limit is at most {MAX_NATIVE_RECURSION_DEPTH}; native calls use the machine stack, this target cannot give them a stack of their own, and this limit is {call_depth_limit}"
                    ),
                    blocking_instruction: None,
                    blocking_callee: None,
                });
            }
            if !native_value_bridge_enabled
                && function_requires_native_value_bridge(function)
            {
                let blocker = function.code.iter().find_map(|instruction| {
                    instruction_requires_native_value_bridge(instruction)
                        .then(|| format!("{:?}", instruction.op))
                });
                return Some(NativeFunctionRejectionProfile {
                    name: function.name.clone(),
                    reason_code: "mixed_value_bridge_disabled".into(),
                    reason: "function signature or bytecode requires the opt-in mixed-value native bridge".into(),
                    blocking_instruction: blocker,
                    blocking_callee: None,
                });
            }
            if too_large_for_native(function) {
                return Some(NativeFunctionRejectionProfile {
                    name: function.name.clone(),
                    reason_code: "function_too_large".into(),
                    reason: "the function is too long, with too many locals or calls or too deep a stack, to be analysed for machine code".into(),
                    blocking_instruction: None,
                    blocking_callee: None,
                });
            }
            if value_targets.binary_search(&index).is_ok() && returns_an_extension(function) {
                return Some(NativeFunctionRejectionProfile {
                    name: function.name.clone(),
                    reason_code: "text_return_through_value".into(),
                    reason: "a call through a function value may or may not hold the text this returns an extension of, which decides what the extension is charged, and only the interpreter can tell".into(),
                    blocking_instruction: None,
                    blocking_callee: None,
                });
            }
            if value_bound[index] && !COMPILE_VALUE_BOUND_LOOPS.load(Ordering::Relaxed) {
                return Some(NativeFunctionRejectionProfile {
                    name: function.name.clone(),
                    reason_code: "value_bound_loop".into(),
                    reason: "the work here is reading and making values through the runtime, which machine code reaches by a call that costs more than the interpreter's own step".into(),
                    blocking_instruction: value_bound_instruction(function, &value_users),
                    blocking_callee: None,
                });
            }
            let mut blocking_ip = None;
            let mut types = infer_native_types(
                function,
                &artifact.functions,
                &artifact.records,
                &mut blocking_ip,
            );
            if let Some(ip) = types.as_ref().and_then(|types| {
                paths::unseen_holder(
                    function,
                    &artifact.functions,
                    &artifact.records,
                    types,
                    &updates[index],
                )
            }) {
                blocking_ip = Some(ip);
                types = None;
            }
            if let Some(append_ip) = types
                .as_ref()
                .and_then(|types| text_append_to_local(function, types))
            {
                return Some(NativeFunctionRejectionProfile {
                    name: function.name.clone(),
                    reason_code: "text_append_to_local".into(),
                    reason: "the VM appends to a text local in place; native handles can be shared, so native code would copy the whole text on every append".into(),
                    blocking_instruction: Some(format!(
                        "bytecode instruction {append_ip}: Add"
                    )),
                    blocking_callee: None,
                });
            }
            if let Some(backedge_ip) = (!matches!(safepoint_status[index], LoopSafepoints::Ready))
                .then(|| {
                    function_loop_backedge_with_arena_allocation(
                        function,
                        &artifact.functions,
                        &allocation_sites[index],
                        &reaches_native_arena_allocation,
                    )
                })
                .flatten()
            {
                return Some(NativeFunctionRejectionProfile {
                    name: function.name.clone(),
                    reason_code: "native_loop_value_arena_retention".into(),
                    reason: format!(
                        "a loop that allocates text, JSON, file or list values cannot retire its dead handles as it turns, so the interpreter, which frees them as it goes, runs it: {}",
                        match &safepoint_status[index] {
                            LoopSafepoints::Blocked(blocker) => blocker.as_str(),
                            _ => "no safepoint was made for it",
                        }
                    ),
                    blocking_instruction: Some(format!(
                        "loop backedge at bytecode instruction {backedge_ip}"
                    )),
                    blocking_callee: None,
                });
            }
            if types.is_none() {
                let blocking_instruction = blocking_ip.and_then(|ip| {
                    function
                        .code
                        .get(ip)
                        .map(|instruction| format!("bytecode instruction {ip}: {:?}", instruction.op))
                });
                return Some(NativeFunctionRejectionProfile {
                    name: function.name.clone(),
                    reason_code: "unsupported_types_or_control_flow".into(),
                    reason: "native type inference could not prove the function's stack and control-flow types".into(),
                    blocking_instruction,
                    blocking_callee: None,
                });
            }
            None
        })
        .collect();
    let mut eligible: Vec<_> = rejected.iter().map(Option::is_none).collect();

    loop {
        let previous_eligibility = eligible.clone();
        let mut changed = false;
        for (index, function) in artifact.functions.iter().enumerate() {
            if !previous_eligibility[index] {
                continue;
            }
            let blocking_call = function
                .code
                .iter()
                .enumerate()
                .find_map(|(ip, instruction)| {
                    let Op::Call(target, _) = &instruction.op else {
                        return None;
                    };
                    (!previous_eligibility.get(*target).copied().unwrap_or(false)
                        || native_list_mutator.get(*target).copied().unwrap_or(false))
                    .then_some((ip, *target))
                });
            if let Some((ip, target)) = blocking_call {
                eligible[index] = false;
                let callee_name = artifact
                    .functions
                    .get(target)
                    .map(|callee| callee.name.clone());
                rejected[index] = Some(NativeFunctionRejectionProfile {
                    name: function.name.clone(),
                    reason_code: "callee_requires_vm".into(),
                    reason: "function calls a callee that is not available in the native subset"
                        .into(),
                    blocking_instruction: Some(format!("Call at bytecode instruction {ip}")),
                    blocking_callee: callee_name,
                });
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    (eligible, rejected)
}

/// Set by differential tests, so that the machine code for value-bound loops is compared with
/// the interpreter although it is not chosen.
#[doc(hidden)]
pub static COMPILE_VALUE_BOUND_LOOPS: AtomicBool = AtomicBool::new(false);

/// Whether machine code runs `op` as the interpreter's operation over decoded operands
/// (`native_host_signature`; the Frames functions are whole-column work and not counted).
fn crosses_the_value_bridge(op: &Op) -> bool {
    !matches!(op, Op::Frames(_)) && native_host_arity(op).is_some()
}

/// Whether `op` crosses the value bridge, itself or in a function it names.
fn reaches_the_value_bridge(op: &Op, users: &[bool]) -> bool {
    match op {
        Op::Call(target, _) | Op::MakeFn(target) | Op::MakeClosure(target, _) => {
            users.get(*target).copied().unwrap_or(false)
        }
        _ => crosses_the_value_bridge(op),
    }
}

/// The first instruction of a loop of `function` that reaches the value bridge.
fn value_bound_instruction(function: &Function, users: &[bool]) -> Option<String> {
    function
        .code
        .iter()
        .enumerate()
        .find_map(|(at, instruction)| {
            let (Op::Jump(target) | Op::JumpIfFalse(target)) = instruction.op else {
                return None;
            };
            let body = function.code.get(target..=at)?;
            body.iter()
                .position(|inner| reaches_the_value_bridge(&inner.op, users))
                .map(|offset| {
                    format!(
                        "bytecode instruction {}: {:?}",
                        target + offset,
                        body[offset].op
                    )
                })
        })
}

/// Whether `function` returns a concatenation whose left side the interpreter may extend in
/// place: one that is not a constant or an earlier concatenation, neither of which can grow. The
/// interpreter lets the function's names go before making the returned text, so it extends that
/// side when nothing else holds it.
fn returns_an_extension(function: &Function) -> bool {
    if function.result != Type::Text {
        return false;
    }
    let Some(depths) = stack_depths(function) else {
        return true;
    };
    let targets = jump_targets(function);
    // The instruction that pushed each value on the stack, where it is known.
    let mut producers: Vec<Option<usize>> = Vec::new();
    for (ip, instruction) in function.code.iter().enumerate() {
        let Some(depth) = depths[ip] else {
            producers.clear();
            continue;
        };
        if targets[ip] || producers.len() != depth {
            producers = vec![None; depth];
        }
        if matches!(instruction.op, Op::Add)
            && depth >= 2
            && function
                .code
                .get(ip + 1)
                .is_some_and(|next| matches!(next.op, Op::Return))
        {
            let fixed = producers[depth - 2].is_some_and(|left| {
                matches!(
                    function.code[left].op,
                    Op::Const(_) | Op::Add | Op::NumberToText
                )
            });
            if !fixed {
                return true;
            }
        }
        let Some((pops, pushes)) = stack_effect(&instruction.op) else {
            producers.clear();
            continue;
        };
        producers.truncate(producers.len().saturating_sub(pops));
        producers.extend(std::iter::repeat_n(Some(ip), pushes));
    }
    false
}

/// The functions that reach the value bridge, and among them those left to the interpreter:
/// the ones that do so inside a loop, and the ones with no loop, which are what such a loop
/// calls. A function whose loops are its own machine work and which converts a value outside
/// them is compiled.
fn value_bound_functions(functions: &[Function]) -> (Vec<bool>, Vec<bool>) {
    let mut users = vec![false; functions.len()];
    loop {
        let mut changed = false;
        for (index, function) in functions.iter().enumerate() {
            if !users[index]
                && function
                    .code
                    .iter()
                    .any(|instruction| reaches_the_value_bridge(&instruction.op, &users))
            {
                users[index] = true;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    let bound = functions
        .iter()
        .zip(&users)
        .map(|(function, user)| {
            let loops = function.code.iter().enumerate().any(|(at, instruction)| {
                matches!(instruction.op, Op::Jump(target) | Op::JumpIfFalse(target) if target <= at)
            });
            *user && (!loops || value_bound_instruction(function, &users).is_some())
        })
        .collect();
    (users, bound)
}

/// Whether all that a loop leaves in the arena are the copies made of lists and rows something
/// else holds (see `native_rows`): most turns make none, so its safepoint is only entered once
/// enough of them have piled up.
fn loop_allocates_only_row_copies(function: &Function, sites: &[bool], ip: usize) -> bool {
    let target = match function.code.get(ip).map(|instruction| &instruction.op) {
        Some(Op::Jump(target)) if *target <= ip => *target,
        _ => return false,
    };
    function.code[target..=ip]
        .iter()
        .enumerate()
        .all(|(offset, instruction)| match &instruction.op {
            Op::Call(_, _) | Op::CallFn(_) => false,
            Op::ListSetLocal(_) | Op::ListPushLocal(_) => true,
            Op::CollectionLocal(changed, _) => !collections::updates_value(*changed),
            _ => !sites.get(target + offset).copied().unwrap_or(false),
        })
}

fn loop_backedge_allocates_arena_values(
    function: &Function,
    functions: &[Function],
    sites: &[bool],
    reaches_native_arena_allocation: &[bool],
    ip: usize,
) -> bool {
    let target = match function.code.get(ip).map(|instruction| &instruction.op) {
        Some(Op::Jump(target) | Op::JumpIfFalse(target)) if *target <= ip => *target,
        _ => return false,
    };
    function.code.get(target..=ip).is_some_and(|loop_body| {
        loop_body
            .iter()
            .enumerate()
            .any(|(offset, instruction)| match &instruction.op {
                Op::Call(callee, _) => reaches_native_arena_allocation
                    .get(*callee)
                    .copied()
                    .unwrap_or(false),
                // Only the functions a value of the called value's type is made from.
                Op::CallFn(argc) => {
                    reaches_native_arena_allocation
                        .last()
                        .copied()
                        .unwrap_or(false)
                        && function_value_call_targets(
                            function,
                            functions,
                            &function_value_signatures(functions),
                            target + offset,
                            *argc,
                        )
                        .iter()
                        .any(|callee| {
                            reaches_native_arena_allocation
                                .get(*callee)
                                .copied()
                                .unwrap_or(false)
                        })
                }
                _ => sites.get(target + offset).copied().unwrap_or(false),
            })
    })
}

fn function_loop_backedge_with_arena_allocation(
    function: &Function,
    functions: &[Function],
    sites: &[bool],
    reaches_native_arena_allocation: &[bool],
) -> Option<usize> {
    (0..function.code.len()).find(|ip| {
        loop_backedge_allocates_arena_values(
            function,
            functions,
            sites,
            reaches_native_arena_allocation,
            *ip,
        )
    })
}

/// The most captured values any closure of `artifact` carries: a call through a function value
/// in machine code has room for that many before its arguments.
pub(crate) fn native_max_captured(artifact: &Artifact) -> usize {
    artifact
        .functions
        .iter()
        .flat_map(|function| &function.code)
        .filter_map(|instruction| match instruction.op {
            Op::MakeClosure(_, captured) => Some(captured),
            _ => None,
        })
        .max()
        .unwrap_or(0)
}
/// The most parameters a function value called through machine code takes.
const NATIVE_MAX_FN_PARAMETERS: usize = 12;

/// The four-bit code of a type a function value passes through machine code, or `None`.
/// The number machine code passes the host to say which higher-order operation it asks for, for
/// the operations that run the function once per element of a list.
pub(crate) fn native_higher_order_code(kind: HigherOrderKind) -> Option<i64> {
    match kind {
        HigherOrderKind::MapList => Some(0),
        HigherOrderKind::FilterList => Some(1),
        HigherOrderKind::FoldList => Some(2),
        HigherOrderKind::AnyList => Some(3),
        HigherOrderKind::AllList => Some(4),
        HigherOrderKind::TryMapList => Some(5),
        HigherOrderKind::SortBy => Some(NATIVE_LIST_OP_SORT_BY),
        HigherOrderKind::SortByKey => Some(NATIVE_LIST_OP_SORT_BY_KEY),
        HigherOrderKind::SortByIntKey => Some(NATIVE_LIST_OP_SORT_BY_INT_KEY),
        HigherOrderKind::MergeSortedByIntKey => Some(NATIVE_LIST_OP_MERGE_SORTED_BY_INT_KEY),
        HigherOrderKind::ParallelMap => Some(NATIVE_LIST_OP_PARALLEL_MAP),
        HigherOrderKind::TryParallelMap => Some(NATIVE_LIST_OP_TRY_PARALLEL_MAP),
        _ => None,
    }
}

pub(crate) fn native_higher_order_kind(code: i64) -> Option<HigherOrderKind> {
    match code {
        0 => Some(HigherOrderKind::MapList),
        1 => Some(HigherOrderKind::FilterList),
        2 => Some(HigherOrderKind::FoldList),
        3 => Some(HigherOrderKind::AnyList),
        4 => Some(HigherOrderKind::AllList),
        5 => Some(HigherOrderKind::TryMapList),
        _ => None,
    }
}

/// Codes for the sorts, `merge_sorted_by_int_key`, `parallel_map` and `try_parallel_map`, which
/// the host runs as the interpreter's own instruction on the operands read from the arena. What
/// the workers of a parallel operation use is committed to the budget on the calling thread, so
/// it is counted with what the calling function charged.
pub(crate) const NATIVE_LIST_OP_SORT_BY: i64 = 6;
pub(crate) const NATIVE_LIST_OP_SORT_BY_KEY: i64 = 7;
pub(crate) const NATIVE_LIST_OP_SORT_BY_INT_KEY: i64 = 8;
/// `sort(xs)` over a list of `Int`, `Float64` or `Text`: no function.
pub(crate) const NATIVE_LIST_OP_SORT_NATURAL: i64 = 9;
/// `merge_sorted_by_int_key(rows, key)` over rows of `Int`, `Float64`, `Bool` or `Text`: the
/// host runs the interpreter's instruction on the rows, and the merged list is a list of the
/// rows' items.
pub(crate) const NATIVE_LIST_OP_MERGE_SORTED_BY_INT_KEY: i64 = 10;
/// `parallel_map(xs, f, workers)`: the result is the interpreter's `Result` holding the list.
pub(crate) const NATIVE_LIST_OP_PARALLEL_MAP: i64 = 11;
/// `try_parallel_map(xs, f, Workers(...))`: a list of `Result`s, one per item.
pub(crate) const NATIVE_LIST_OP_TRY_PARALLEL_MAP: i64 = 12;

/// Whether a host list operation is a parallel one: its last operand is the worker limit (an
/// `Int`) or the `Workers` record, above the function value and the list.
pub(crate) fn native_parallel_list_op(code: i64) -> bool {
    matches!(
        code,
        NATIVE_LIST_OP_PARALLEL_MAP | NATIVE_LIST_OP_TRY_PARALLEL_MAP
    )
}

/// What machine code needs to know about an instruction the host runs on lists: its code and the
/// function it names when the instruction carries one.
pub(crate) struct NativeHostListOp {
    pub(crate) code: i64,
    /// The function the instruction names itself (`Op::SortBy(target)`), if it does; otherwise a
    /// function value is on the stack.
    pub(crate) static_target: Option<usize>,
    /// Whether the instruction takes a function at all (`sort` takes none).
    pub(crate) takes_function: bool,
}

/// The sorts, in the form that carries a function index and the form that takes
/// a function value from the stack.
pub(crate) fn native_host_list_op(op: &Op) -> Option<NativeHostListOp> {
    let (code, static_target) = match op {
        Op::SortBy(target) => (NATIVE_LIST_OP_SORT_BY, Some(*target)),
        Op::SortByKey(target) => (NATIVE_LIST_OP_SORT_BY_KEY, Some(*target)),
        Op::SortByIntKey(target) => (NATIVE_LIST_OP_SORT_BY_INT_KEY, Some(*target)),
        Op::MergeSortedByIntKey(target) => (NATIVE_LIST_OP_MERGE_SORTED_BY_INT_KEY, Some(*target)),
        Op::ParallelMap(target) => (NATIVE_LIST_OP_PARALLEL_MAP, Some(*target)),
        Op::SortNatural => {
            return Some(NativeHostListOp {
                code: NATIVE_LIST_OP_SORT_NATURAL,
                static_target: None,
                takes_function: false,
            })
        }
        Op::HigherOrder(kind) => {
            let code = native_higher_order_code(*kind)?;
            if code < NATIVE_LIST_OP_SORT_BY {
                return None;
            }
            (code, None)
        }
        _ => return None,
    };
    Some(NativeHostListOp {
        code,
        static_target,
        takes_function: true,
    })
}

/// The code of an instruction the host runs for machine code over a list and a function.
pub(crate) fn native_host_op_code(op: &Op) -> Option<i64> {
    match op {
        Op::HigherOrder(kind) => native_higher_order_code(*kind),
        other => native_host_list_op(other).map(|list_op| list_op.code),
    }
}

/// The operands the instruction pops: the list, the function value if it takes one from the
/// stack, the initial value of a fold.
fn native_host_op_pops(op: &Op) -> usize {
    match op {
        Op::HigherOrder(
            HigherOrderKind::FoldList
            | HigherOrderKind::ParallelMap
            | HigherOrderKind::TryParallelMap,
        ) => 3,
        Op::ParallelMap(_) => 2,
        Op::HigherOrder(_) => 2,
        _ => 1,
    }
}

/// The functions that have no effect beyond their result, and call only such functions: made
/// of arithmetic, comparisons, local variables, records, lists, arrays and options, with no output, no
/// input, no time, no function values to call and no higher-order operation. A higher-order
/// helper that has run some elements of such a function and then gives up can have the
/// interpreter run the whole operation again, with nothing to undo but the steps and the
/// allocation it charged.
fn effect_free_functions(artifact: &Artifact) -> Vec<bool> {
    let mut free = vec![true; artifact.functions.len()];
    loop {
        let mut changed = false;
        for (index, function) in artifact.functions.iter().enumerate() {
            if !free[index] {
                continue;
            }
            let pure = function
                .code
                .iter()
                .all(|instruction| match &instruction.op {
                    Op::Call(target, _) => free.get(*target).copied().unwrap_or(false),
                    Op::Const(_)
                    | Op::Constant(_)
                    | Op::Load(_)
                    | Op::Store(_)
                    | Op::Pop
                    | Op::Add
                    | Op::Subtract
                    | Op::Multiply
                    | Op::Negate
                    | Op::Not
                    | Op::Equal
                    | Op::NotEqual
                    | Op::Less
                    | Op::LessEqual
                    | Op::Greater
                    | Op::GreaterEqual
                    | Op::Jump(_)
                    | Op::JumpIfFalse(_)
                    | Op::Return
                    | Op::Length
                    | Op::Index
                    | Op::MakeList(_)
                    | Op::MakeTypedList(_)
                    | Op::Divide
                    | Op::FloatSqrt
                    | Op::IntegerDivide
                    | Op::FloorDivide
                    | Op::Remainder
                    | Op::MakeRecord(_, _)
                    | Op::GetField(_, _)
                    | Op::Assert
                    | Op::AssertFail { .. }
                    | Op::AssertValues
                    | Op::MakeNone
                    | Op::MakeSome
                    | Op::IsSome
                    | Op::ListGetOption
                    | Op::ListPush
                    | Op::ListPushLocal(_)
                    | Op::ListSet
                    | Op::ListSetLocal(_)
                    | Op::Collection(_)
                    | Op::CollectionLocal(_, _)
                    | Op::Math(_)
                    | Op::IntToFloat
                    | Op::FloatToInt
                    | Op::Float64Bits
                    | Op::MakeFn(_)
                    | Op::MakeClosure(_, _) => true,
                    // An array function works out a new array or a number from its operands:
                    // the random ones continue a stream from a seed they are given.
                    Op::Array(_, _) => true,
                    Op::Codec(function) => function.is_integer_bit_operation(),
                    _ => false,
                });
            if !pure {
                free[index] = false;
                changed = true;
            }
        }
        if !changed {
            return free;
        }
    }
}

pub(crate) fn native_fn_type_code(ty: &Type) -> Option<i64> {
    match ty {
        Type::Int => Some(1),
        Type::Float64 => Some(2),
        Type::Bool => Some(3),
        Type::Text => Some(4),
        Type::Unit => Some(5),
        // A list is a descriptor handle in one word, passed and returned as a direct call does.
        Type::List(item) => match **item {
            Type::Int => Some(6),
            Type::Float64 => Some(7),
            Type::Bool => Some(8),
            Type::Text => Some(9),
            _ => None,
        },
        _ => None,
    }
}

/// Set in a signature word that uses the wide encoding (`native_fn_wide_signature_word`); the
/// narrow encoding never sets it, so the two cannot be confused.
pub(crate) const NATIVE_WIDE_SIGNATURE: i64 = i64::MIN;
/// The bits of a type code in the wide encoding, and the most parameters it holds.
pub(crate) const NATIVE_WIDE_CODE_BITS: u32 = 7;
const NATIVE_MAX_WIDE_PARAMETERS: usize = 8;
/// The wide code of a record is this plus its index among the artifact's records.
const NATIVE_WIDE_RECORD_BASE: i64 = 16;
const NATIVE_WIDE_MAX_RECORDS: usize = 48;
/// Added to the code of an item to say "a list of" it.
const NATIVE_WIDE_LIST: i64 = 64;

/// The code of a type in the wide encoding: seven bits, the low six naming a scalar, Text, Unit or
/// a record of scalars (by index), and the top bit saying the type is a list of that.
pub(crate) fn native_fn_wide_code(
    ty: &Type,
    records: &[guion_model::RecordDefinition],
) -> Option<i64> {
    let base = |ty: &Type| -> Option<i64> {
        match ty {
            Type::Int => Some(1),
            Type::Float64 => Some(2),
            Type::Bool => Some(3),
            Type::Text => Some(4),
            Type::Unit => Some(5),
            Type::Record(_) => {
                let index = scalar_record_index(ty, records)?;
                (index < NATIVE_WIDE_MAX_RECORDS).then_some(NATIVE_WIDE_RECORD_BASE + index as i64)
            }
            _ => None,
        }
    };
    match ty {
        Type::List(item) if **item != Type::Unit => Some(base(item)? | NATIVE_WIDE_LIST),
        other => base(other),
    }
}

/// The wide signature word: the top bit, then seven bits for each parameter and the result's code
/// at bit 56. It names a type the four-bit codes cannot (a record, a list of records) and holds
/// at most eight parameters.
pub(crate) fn native_fn_wide_signature_word(
    parameters: &[Type],
    result: &Type,
    records: &[guion_model::RecordDefinition],
) -> Option<i64> {
    if parameters.len() > NATIVE_MAX_WIDE_PARAMETERS {
        return None;
    }
    let mut word = NATIVE_WIDE_SIGNATURE;
    for (index, ty) in parameters.iter().enumerate() {
        if *ty == Type::Unit {
            return None;
        }
        word |= native_fn_wide_code(ty, records)? << (index as u32 * NATIVE_WIDE_CODE_BITS);
    }
    Some(
        word | (native_fn_wide_code(result, records)?
            << (NATIVE_MAX_WIDE_PARAMETERS as u32 * NATIVE_WIDE_CODE_BITS)),
    )
}

/// Packs the parameter types of a function value and its result type into one word: four bits per
/// parameter, then the result's code at bit 48. A function value whose types the four-bit codes
/// cannot name (a record parameter or result) takes the wide word instead, which has the top bit
/// set, so every narrow signature and the cost of calling through it stay as they were.
pub(crate) fn native_fn_signature_word(
    parameters: &[Type],
    result: &Type,
    records: &[guion_model::RecordDefinition],
) -> Option<i64> {
    if let Some(word) = native_fn_narrow_signature_word(parameters, result) {
        return Some(word);
    }
    native_fn_wide_signature_word(parameters, result, records)
}

fn native_fn_narrow_signature_word(parameters: &[Type], result: &Type) -> Option<i64> {
    if parameters.len() > NATIVE_MAX_FN_PARAMETERS {
        return None;
    }
    let mut word = 0_i64;
    for (index, ty) in parameters.iter().enumerate() {
        if *ty == Type::Unit {
            return None;
        }
        word |= native_fn_type_code(ty)? << (index * 4);
    }
    Some(word | (native_fn_type_code(result)? << 48))
}

/// A function-value type machine code can pass around: scalar, Text, list and record-of-scalars
/// parameters and a scalar, Text, list, record or Unit result.
fn native_fn_type_ok(ty: &Type, records: &[guion_model::RecordDefinition]) -> bool {
    matches!(ty, Type::Fn(parameters, result)
        if native_fn_signature_word(parameters, result, records).is_some())
}

/// Every function some `MakeFn` or `MakeClosure` names: the only functions a function value can
/// call.
fn function_value_targets(functions: &[Function]) -> Vec<usize> {
    let mut targets: Vec<usize> = functions
        .iter()
        .flat_map(|function| function.code.iter())
        .filter_map(|instruction| match &instruction.op {
            Op::MakeFn(target) | Op::MakeClosure(target, _) => Some(*target),
            _ => None,
        })
        .collect();
    targets.sort_unstable();
    targets.dedup();
    targets.retain(|target| *target < functions.len());
    targets
}

fn native_result_types(
    result: &Type,
    records: &[guion_model::RecordDefinition],
) -> Option<Vec<Type>> {
    match result {
        Type::Fn(_, _) if native_fn_type_ok(result, records) => Some(vec![result.clone()]),
        // Unit is one word holding zero.
        Type::Int | Type::Float64 | Type::Bool | Type::Unit => Some(vec![result.clone()]),
        Type::Record(name) => {
            let definition = records.iter().find(|record| record.name == *name)?;
            if native_record_has_native_layout(definition, records) {
                let mut words = Vec::new();
                native_record_word_types(definition, records, &mut words);
                Some(words)
            } else {
                Some(vec![result.clone()])
            }
        }
        // An array comes back as the handle of its view; the interpreter takes the array the
        // view holds, so nothing is copied or charged on the way out.
        Type::Array(_) => Some(vec![result.clone()]),
        // A list of words or of Text comes back as the handle of a list the function made.
        Type::List(item)
            if matches!(
                **item,
                Type::Int
                    | Type::Float64
                    | Type::Bool
                    | Type::Text
                    | Type::Array(_)
                    | Type::Record(_)
            ) =>
        {
            Some(vec![result.clone()])
        }
        // A list of rows comes back as the handle list of row descriptors the function made, or
        // as the interpreter's own list of rows it was handed.
        Type::List(item)
            if matches!(&**item, Type::List(row)
                if matches!(**row, Type::Int | Type::Float64 | Type::Bool | Type::Text)) =>
        {
            Some(vec![result.clone()])
        }
        Type::Text
        | Type::Bytes
        | Type::Map(_)
        | Type::Option(_)
        | Type::Result(_, _)
        | Type::TaskError
        | Type::Json
        | Type::JsonError
        | Type::FileError
        | Type::HttpError
        | Type::NativeResource(_) => Some(vec![result.clone()]),
        _ => None,
    }
}

fn native_cloned_value_bytes(ty: &Type) -> usize {
    match ty {
        Type::Record(name) => std::mem::size_of::<String>().saturating_add(name.len()),
        _ => 0,
    }
}

fn native_value_clone_uses_helper(ty: &Type) -> bool {
    matches!(
        ty,
        Type::Bytes
            | Type::Option(_)
            | Type::Result(_, _)
            | Type::TaskError
            | Type::JsonError
            | Type::FileError
            | Type::HttpError
            | Type::NativeResource(_)
    )
}

/// The index of the record type, when `ty` is a record whose fields are all scalars or such
/// records (and no list), the layout whose descriptors are copied into the arena to be kept.
pub(crate) fn native_scalar_record_index(
    ty: &Type,
    records: &[guion_model::RecordDefinition],
) -> Option<usize> {
    scalar_record_index(ty, records)
}

/// A record the arena holds as a value, not as a block of words: one with a Text, Array or other
/// field the native layout has no word for. Machine code passes it as an arena handle.
pub(crate) fn native_value_record(ty: &Type, records: &[guion_model::RecordDefinition]) -> bool {
    let Type::Record(name) = ty else {
        return false;
    };
    records
        .iter()
        .find(|record| record.name == *name)
        .is_some_and(|record| !native_record_has_native_layout(record, records))
}

/// The index of the record type, when `ty` is a record with a native layout: a block of words
/// (scalars, lists and such records). Its descriptors point into generated code's frame, so a
/// list keeps the arena's own copy of each.
pub(crate) fn layout_record_index(
    ty: &Type,
    records: &[guion_model::RecordDefinition],
) -> Option<usize> {
    let Type::Record(name) = ty else {
        return None;
    };
    let index = records.iter().position(|record| record.name == *name)?;
    native_record_has_native_layout(&records[index], records).then_some(index)
}

pub(crate) fn scalar_record_index(
    ty: &Type,
    records: &[guion_model::RecordDefinition],
) -> Option<usize> {
    let Type::Record(name) = ty else {
        return None;
    };
    native_inline_record(ty, records)?;
    records.iter().position(|record| record.name == *name)
}

fn native_list_kind(item_type: &Type) -> Option<i64> {
    match item_type {
        Type::Float64 => Some(1),
        Type::Int => Some(2),
        Type::Bool => Some(3),
        Type::Text
        | Type::Bytes
        | Type::List(_)
        | Type::Map(_)
        | Type::Option(_)
        | Type::Result(_, _)
        | Type::TaskError
        | Type::Json
        | Type::JsonError
        | Type::FileError
        | Type::HttpError
        | Type::NativeResource(_)
        | Type::Array(_)
        | Type::Record(_) => Some(4),
        _ => None,
    }
}

fn function_has_backward_jump(function: &Function) -> bool {
    function.code.iter().enumerate().any(|(ip, instruction)| {
        matches!(&instruction.op, Op::Jump(target) | Op::JumpIfFalse(target) if *target <= ip)
    })
}

/// The print kind of a record (this plus the record's index): a pointer to its words when it
/// has a native layout, else the handle of the value the arena holds.
pub(crate) const NATIVE_PRINT_RECORD_BASE: i64 = 0x100;
/// The print kind of a list of records (this plus the record's index).
pub(crate) const NATIVE_PRINT_RECORD_LIST_BASE: i64 = 0x1_0000;
/// The print kinds of a list of `Int`, `Float64`, `Bool` or `Text` (this plus 0 to 3), and of a
/// list of such lists (plus 4 to 7): the list's handle.
pub(crate) const NATIVE_PRINT_LIST_BASE: i64 = 0x10;

/// The list type a print kind from `NATIVE_PRINT_LIST_BASE` stands for.
pub(crate) fn native_print_list_type(kind: i64) -> Option<Type> {
    let item = match (kind - NATIVE_PRINT_LIST_BASE) % 4 {
        0 => Type::Int,
        1 => Type::Float64,
        2 => Type::Bool,
        _ => Type::Text,
    };
    match kind - NATIVE_PRINT_LIST_BASE {
        0..=3 => Some(Type::List(Box::new(item))),
        4..=7 => Some(Type::List(Box::new(Type::List(Box::new(item))))),
        _ => None,
    }
}

/// What `print` is told for a map of numbers or text.
pub(crate) const NATIVE_PRINT_MAP: i64 = 5;

fn native_print_kind(value_type: &Type, records: &[guion_model::RecordDefinition]) -> Option<i64> {
    let record_kind = |ty: &Type, base: i64| match ty {
        Type::Record(name) => {
            let index = records.iter().position(|record| record.name == *name)?;
            let index = i64::try_from(index).ok()?;
            (index < NATIVE_PRINT_RECORD_LIST_BASE - NATIVE_PRINT_RECORD_BASE)
                .then_some(base + index)
        }
        _ => None,
    };
    let scalar = |ty: &Type| match ty {
        Type::Int => Some(0),
        Type::Float64 => Some(1),
        Type::Bool => Some(2),
        Type::Text => Some(3),
        _ => None,
    };
    match value_type {
        Type::Int => Some(1),
        Type::Float64 => Some(2),
        Type::Bool => Some(3),
        Type::Text => Some(4),
        // A map of numbers or text is the interpreter's own value, printed as it prints it.
        Type::Map(item) if scalar(item).is_some() => Some(NATIVE_PRINT_MAP),
        Type::Record(_) => record_kind(value_type, NATIVE_PRINT_RECORD_BASE),
        Type::List(item) => match &**item {
            Type::List(row) => scalar(row).map(|offset| NATIVE_PRINT_LIST_BASE + 4 + offset),
            item => scalar(item)
                .map(|offset| NATIVE_PRINT_LIST_BASE + offset)
                .or_else(|| record_kind(item, NATIVE_PRINT_RECORD_LIST_BASE)),
        },
        _ => None,
    }
}

/// How many operands an instruction takes from the stack and how many it leaves.
fn stack_effect(op: &Op) -> Option<(usize, usize)> {
    Some(match op {
        Op::Const(_) | Op::Constant(_) | Op::Load(_) | Op::Args => (0, 1),
        Op::Store(_) | Op::Pop | Op::JumpIfFalse(_) | Op::Print | Op::PrintErr | Op::Return => {
            (1, 0)
        }
        Op::Negate
        | Op::Not
        | Op::Assert
        | Op::FloatSqrt
        | Op::IntToFloat
        | Op::FloatToInt
        | Op::RandomSeed
        | Op::RandomAdvance
        | Op::RandomBits
        | Op::RandomUnitFloat
        | Op::TextChars
        | Op::JsonTryText
        | Op::JsonTryInt
        | Op::JsonParse
        | Op::JsonStringify
        | Op::FileNextLine
        | Op::IsOk
        | Op::IsSome
        | Op::Unwrap
        | Op::TryResult
        | Op::GetError
        | Op::MakeOk
        | Op::MakeErr
        | Op::MakeSome => (1, 1),
        Op::JsonTryGet | Op::RandomBelow => (2, 1),
        Op::Math(function) => (function.arity(), 1),
        Op::Codec(function) if function.is_integer_bit_operation() => (function.arity(), 1),
        Op::MakeNone => (0, 1),
        Op::TextSlice | Op::TextFind | Op::TextReplace => (3, 1),
        Op::TextSplit | Op::TextJoin => (2, 1),
        Op::TextTrim | Op::NumberToText | Op::TextLower | Op::TextUpper => (1, 1),
        Op::Length | Op::GetField(_, _) => (1, 1),
        Op::Array(function, _) => (function.arity(), 1),
        Op::List(function) => (function.arity(), 1),
        Op::Collection(function) => (function.arity(), 1),
        Op::CollectionLocal(function, _) if *function == paths::READ_RECORD => (1, 1),
        Op::CollectionLocal(function, _) => (
            function.arity().checked_sub(1)?,
            usize::from(*function == guion_model::CollectionFunction::TakeItem),
        ),
        Op::Show(_) | Op::Format(_) => (guion_vm_core::show_arity(op)?, 1),
        Op::AssertValues => (3, 0),
        Op::AssertFail { operands, message } => {
            (usize::from(*operands) * 2 + usize::from(*message), 0)
        }
        Op::Index => (2, 1),
        Op::MakeRecord(_, count) => (*count, 1),
        Op::MakeMap(count) => (count.checked_mul(2)?, 1),
        Op::MakeList(count) => (*count, 1),
        Op::MakeTypedList(_) | Op::MakeTypedMap(_) | Op::JsonArray | Op::JsonObject => (0, 1),
        Op::JsonInt => (1, 1),
        Op::JsonText => (1, 1),
        Op::FileOpenLines | Op::FileClose => (1, 1),
        Op::TextCollapseWhitespace => (1, 1),
        Op::TimeParseTimestamp => (1, 1),
        Op::TimeFormatUtc => (1, 1),
        op if native_host_arity(op).is_some() => (native_host_arity(op)?, 1),
        Op::MapKeys => (1, 1),
        Op::JsonIndex => (2, 1),
        Op::JsonGet => (2, 1),
        Op::JsonSetLocal(_) => (2, 0),
        Op::MapSet => (3, 1),
        Op::MapHas => (2, 1),
        Op::WriteTextAtomic => (2, 1),
        Op::ListSetLocal(_) | Op::ArraySetLocal(_) => (2, 0),
        Op::ListPushLocal(_) | Op::JsonPushLocal(_) => (1, 0),
        Op::ListSet => (3, 1),
        Op::ListPush => (2, 1),
        Op::Add
        | Op::Subtract
        | Op::Multiply
        | Op::Equal
        | Op::NotEqual
        | Op::Less
        | Op::LessEqual
        | Op::Greater
        | Op::GreaterEqual
        | Op::Divide => (2, 1),
        Op::IntegerDivide | Op::FloorDivide | Op::Remainder => (2, 1),
        Op::Call(_, argc) => (*argc, 1),
        Op::MakeFn(_) => (0, 1),
        Op::MakeClosure(_, captured) => (*captured, 1),
        Op::CallFn(argc) => (*argc + 1, 1),
        op if native_host_op_code(op).is_some() => (native_host_op_pops(op), 1),
        Op::Jump(_) => (0, 0),
        _ => return None,
    })
}

/// The most cells of the tables machine code's analyses keep, a row for every instruction and a
/// column for every local and stack value. A function that needs more runs in the interpreter:
/// those analyses, and the code generator after them, take memory and time that grow with the
/// square of its length, so their size is bounded here.
const MAX_NATIVE_ANALYSIS_CELLS: usize = 500_000;

/// The most cells at the places jumps meet. Each costs the code generator far more than a cell
/// elsewhere: it passes every value live there from each way in.
const MAX_NATIVE_JOIN_CELLS: usize = 30_000;

/// The most calls, to functions and to what the runtime does (`map_set`, `set_add`, text made of
/// a number). Each saves the values the interpreter would go on with, which takes the code
/// generator 25 to 70 KB; a function with more of them runs in the interpreter.
const MAX_NATIVE_CALLS: usize = 6_000;

/// Which instructions some jump goes to.
fn jump_targets(function: &Function) -> Vec<bool> {
    let mut targets = vec![false; function.code.len()];
    for instruction in &function.code {
        if let Op::Jump(target) | Op::JumpIfFalse(target) = instruction.op {
            if let Some(mark) = targets.get_mut(target) {
                *mark = true;
            }
        }
    }
    targets
}

fn too_large_for_native(function: &Function) -> bool {
    let rows = function.code.len();
    let locals = function.local_count;
    if rows.saturating_mul(locals.saturating_add(1)) > MAX_NATIVE_ANALYSIS_CELLS {
        return true;
    }
    let calls = function
        .code
        .iter()
        .filter(|instruction| match &instruction.op {
            Op::Call(_, _) | Op::CallFn(_) => true,
            // Of numbers and lists of them these are machine code of their own.
            Op::Add | Op::Equal | Op::NotEqual | Op::Index | Op::Length | Op::GetField(_, _) => {
                false
            }
            op => native_host_op_code(op).is_some() || native_direct_operation_index(op).is_some(),
        });
    if calls.count() > MAX_NATIVE_CALLS {
        return true;
    }
    let Some(depths) = stack_depths(function) else {
        return false;
    };
    let width = |ip: usize| {
        depths
            .get(ip)
            .copied()
            .flatten()
            .map_or(locals, |depth| depth.saturating_add(locals))
    };
    let cells = (0..rows).fold(0_usize, |sum, ip| sum.saturating_add(width(ip)));
    let targets = jump_targets(function);
    let join_cells = (0..rows)
        .filter(|ip| targets[*ip])
        .fold(0_usize, |sum, ip| sum.saturating_add(width(ip)));
    cells > MAX_NATIVE_ANALYSIS_CELLS || join_cells > MAX_NATIVE_JOIN_CELLS
}

fn compute_stack_depths(function: &Function) -> Option<Vec<Option<usize>>> {
    if function.code.is_empty() {
        return None;
    }
    let mut depths = vec![None; function.code.len()];
    depths[0] = Some(0);
    let mut pending = VecDeque::from([0]);
    while let Some(ip) = pending.pop_front() {
        let depth = depths[ip]?;
        let op = &function.code[ip].op;
        let (pops, pushes) = stack_effect(op)?;
        if depth < pops {
            return None;
        }
        let next_depth = depth - pops + pushes;
        let mut successors = Vec::with_capacity(2);
        match op {
            Op::Return => {}
            Op::Jump(target) => successors.push(*target),
            Op::JumpIfFalse(target) => {
                successors.push(*target);
                successors.push(ip + 1);
            }
            _ => successors.push(ip + 1),
        }
        for successor in successors {
            if successor >= function.code.len() {
                return None;
            }
            match depths[successor] {
                Some(existing) if existing != next_depth => return None,
                Some(_) => {}
                None => {
                    depths[successor] = Some(next_depth);
                    pending.push_back(successor);
                }
            }
        }
    }
    Some(depths)
}

/// Operations that run other guest code against the budget: a call, a call through a function
/// value, or a higher-order operation. Each ends its block; the fuel the function reserved is
/// settled before it, and what follows reserves afresh.
fn ends_block_with_a_call(op: &Op) -> bool {
    match op {
        Op::Call(_, _) | Op::CallFn(_) => true,
        op if native_host_op_code(op).is_some() => true,
        Op::List(guion_model::ListFunction::Argsort) => true,
        _ => false,
    }
}

fn bytecode_block_layout(
    function: &Function,
    depths: &[Option<usize>],
) -> Option<(Vec<Option<usize>>, Vec<usize>)> {
    let instruction_count = function.code.len();
    if instruction_count == 0 || depths.len() != instruction_count {
        return None;
    }

    let mut leaders = vec![false; instruction_count];
    leaders[0] = true;
    for (ip, instruction) in function.code.iter().enumerate() {
        if depths[ip].is_none() {
            // Preserve the existing isolated exit for unreachable bytecode.
            leaders[ip] = true;
            continue;
        }
        match &instruction.op {
            Op::Jump(target) => {
                *leaders.get_mut(*target)? = true;
            }
            Op::JumpIfFalse(target) => {
                *leaders.get_mut(*target)? = true;
                *leaders.get_mut(ip.checked_add(1)?)? = true;
            }
            op if ends_block_with_a_call(op)
                && ip + 1 < instruction_count
                && depths[ip + 1].is_some() =>
            {
                leaders[ip + 1] = true;
            }
            Op::JsonSetLocal(_) | Op::ArraySetLocal(_)
                if ip + 1 < instruction_count && depths[ip + 1].is_some() =>
            {
                leaders[ip + 1] = true;
            }
            Op::JsonPushLocal(_) if ip + 1 < instruction_count && depths[ip + 1].is_some() => {
                leaders[ip + 1] = true;
            }
            Op::WriteTextAtomic if ip + 1 < instruction_count && depths[ip + 1].is_some() => {
                leaders[ip + 1] = true;
            }
            _ => {}
        }
    }

    let mut leader_indices = vec![None; instruction_count];
    let mut block_for_ip = Vec::with_capacity(instruction_count);
    let mut next_block = 0;
    let mut current_block = None;
    for (ip, is_leader) in leaders.into_iter().enumerate() {
        if is_leader {
            current_block = Some(next_block);
            leader_indices[ip] = current_block;
            next_block += 1;
        }
        block_for_ip.push(current_block?);
    }
    Some((leader_indices, block_for_ip))
}

// Reserve enough fuel at function entry and loop headers for the longest
// reachable path to the next header or return. Backedges make new regions.
fn fuel_reservation_requirements(
    function: &Function,
    leader_indices: &[Option<usize>],
    block_for_ip: &[usize],
    block_instruction_counts: &[usize],
) -> Option<Vec<usize>> {
    if leader_indices.len() != function.code.len()
        || block_for_ip.len() != function.code.len()
        || block_instruction_counts.is_empty()
    {
        return None;
    }

    let block_starts: Vec<_> = leader_indices
        .iter()
        .enumerate()
        .filter_map(|(ip, block)| block.map(|_| ip))
        .collect();
    if block_starts.len() != block_instruction_counts.len() {
        return None;
    }

    let mut region_starts = vec![false; block_instruction_counts.len()];
    region_starts[0] = true;
    let mut successors = vec![Vec::new(); block_instruction_counts.len()];

    for block in 0..block_starts.len() {
        if block_instruction_counts[block] == 0 {
            continue;
        }
        let start = block_starts[block];
        let end = block_starts
            .get(block + 1)
            .copied()
            .unwrap_or(function.code.len());
        let last_ip = (start..end)
            .rev()
            .find(|ip| block_for_ip.get(*ip).copied() == Some(block))?;
        let mut add_successor = |target_ip: usize| -> Option<()> {
            let target_block = *block_for_ip.get(target_ip)?;
            if !successors[block].contains(&target_block) {
                successors[block].push(target_block);
            }
            if target_ip <= last_ip {
                region_starts[target_block] = true;
            }
            Some(())
        };

        match &function.code[last_ip].op {
            Op::Jump(target) => add_successor(*target)?,
            Op::JumpIfFalse(target) => {
                add_successor(*target)?;
                add_successor(last_ip.checked_add(1)?)?;
            }
            op if ends_block_with_a_call(op) => {
                add_successor(last_ip.checked_add(1)?)?;
                // The callee spends from the same fuel the caller reserved, so what follows
                // a call is checked afresh instead of relying on the reservation made before it.
                let after = *block_for_ip.get(last_ip.checked_add(1)?)?;
                region_starts[after] = true;
            }
            Op::Return => {}
            _ if last_ip + 1 < function.code.len() => add_successor(last_ip + 1)?,
            _ => return None,
        }
    }

    let mut longest_region_path = vec![0usize; block_instruction_counts.len()];
    for block in (0..block_instruction_counts.len()).rev() {
        if block_instruction_counts[block] == 0 {
            continue;
        }
        let longest_tail = successors[block]
            .iter()
            .copied()
            .filter(|successor| !region_starts[*successor])
            .map(|successor| longest_region_path[successor])
            .max()
            .unwrap_or(0);
        longest_region_path[block] = block_instruction_counts[block].checked_add(longest_tail)?;
    }

    Some(
        longest_region_path
            .into_iter()
            .zip(region_starts)
            .map(|(required, region_start)| if region_start { required } else { 0 })
            .collect(),
    )
}

#[cfg(test)]
mod direct_operation_slot_tests {
    use super::*;
    use guion_model::{ArrayFunction, ElementType};

    // Every Frames function that is native has a slot inside the table (`frames_1` to `frames_8`), and one with more
    // arguments than the bridge takes is not native: it runs in the interpreter's tier and the compiler never meets it.
    #[test]
    fn frames_direct_operation_slots_stay_inside_the_table() {
        for function in guion_model::FramesFunction::ALL {
            let slot = native_direct_operation_index(&Op::Frames(function));
            assert_eq!(
                slot.is_some(),
                native_frames_function(function),
                "{function:?}"
            );
            if let Some(slot) = slot {
                assert!(
                    function.arity() <= NATIVE_BRIDGE_MAX_ARGUMENTS,
                    "{function:?}"
                );
                assert_eq!(
                    NATIVE_DIRECT_OPERATION_NAMES[slot],
                    format!("frames_{}", function.arity())
                );
            }
        }
        // the six-argument `native_bytes_gather` is native
        assert!(native_frames_function(
            guion_model::FramesFunction::BytesGather
        ));
    }

    #[test]
    fn list_direct_operation_slots_stay_inside_the_table() {
        for function in guion_model::ListFunction::ALL {
            let slot = native_direct_operation_index(&Op::List(function));
            assert_eq!(
                slot.is_some(),
                native_list_function(function),
                "{function:?}"
            );
            if let Some(slot) = slot {
                assert!(
                    (40..NATIVE_DIRECT_OPERATION_NAMES.len()).contains(&slot),
                    "{function:?} slot {slot}"
                );
            }
        }
    }

    #[test]
    fn array_direct_operation_slots_stay_inside_the_table() {
        for function in ArrayFunction::ALL.iter().copied() {
            let slot = native_direct_operation_index(&Op::Array(function, ElementType::F64));
            let wanted = native_array_function(function) && (1..=3).contains(&function.arity());
            assert_eq!(slot.is_some(), wanted, "{function:?}");
            if let Some(slot) = slot {
                assert!(
                    (37..NATIVE_DIRECT_OPERATION_NAMES.len()).contains(&slot),
                    "{function:?} slot {slot}"
                );
            }
        }
    }
}
