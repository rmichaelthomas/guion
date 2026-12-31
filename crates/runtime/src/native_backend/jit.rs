//! Machine code through Cranelift: the `jit` feature. Without it a runtime has no
//! `NativeBackend` and runs everything in the VM.

#![allow(clippy::wildcard_imports)]

use super::*;
use cranelift_codegen::{
    ir::{
        condcodes::{FloatCC, IntCC},
        types, AbiParam, BlockArg, FuncRef, InstBuilder, MemFlagsData, Signature, StackSlot,
        StackSlotData, StackSlotKind, UserFuncName,
    },
    Context,
};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Variable};
use cranelift_jit::{JITBuilder, JITModule};
use cranelift_module::{default_libcall_names, FuncId, Linkage, Module};
use guion_model::CollectionFunction;
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

/// A JIT module and the pages its machine code lives in. Cranelift leaves those pages mapped
/// when a module is dropped; this gives them back, so a process that loads one program after
/// another (`guion test` over many files) does not keep the code of all of them.
struct ModuleMemory(Option<JITModule>);

impl std::ops::Deref for ModuleMemory {
    type Target = JITModule;
    fn deref(&self) -> &JITModule {
        self.0
            .as_ref()
            .expect("the module is used only while compiling")
    }
}

impl std::ops::DerefMut for ModuleMemory {
    fn deref_mut(&mut self) -> &mut JITModule {
        self.0
            .as_mut()
            .expect("the module is used only while compiling")
    }
}

/// How many modules hold machine code now, for the test that they are given back.
static LIVE_MODULES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

#[doc(hidden)]
pub fn live_native_modules() -> usize {
    LIVE_MODULES.load(Ordering::SeqCst)
}

impl ModuleMemory {
    fn new(module: JITModule) -> Self {
        LIVE_MODULES.fetch_add(1, Ordering::SeqCst);
        ModuleMemory(Some(module))
    }
}

impl Drop for ModuleMemory {
    fn drop(&mut self) {
        if let Some(module) = self.0.take() {
            // SAFETY: the owner is the backend that compiled the module or the last
            // `NativeCode` holding its addresses. Every call into the code goes through a
            // `NativeCode` it holds for the length of the call, so none is running and no
            // address is used again.
            unsafe { module.free_memory() };
            LIVE_MODULES.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

/// Keeps a module's pages for as long as a `NativeCode` can call into them.
pub(super) struct CodePages(#[allow(dead_code)] std::sync::Mutex<ModuleMemory>);

impl fmt::Debug for CodePages {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CodePages")
    }
}

pub(crate) struct NativeBackend {
    module: ModuleMemory,
    reserve_fuel: FuncId,
    release_fuel: FuncId,
    poll_cancellation: FuncId,
    make_list: FuncId,
    list_set_float_copy: FuncId,
    list_set_int_copy: FuncId,
    list_set_bool_copy: FuncId,
    list_set_float_local: FuncId,
    list_set_int_local: FuncId,
    list_set_bool_local: FuncId,
    list_push: FuncId,
    list_push_value: FuncId,
    list_push_local_counted: FuncId,
    /// `COLLECTION_HELPERS`, in its order.
    collection_helpers: Vec<FuncId>,
    /// The updates inside maps, by function (see `paths`), and what the code made for them holds
    /// the addresses of.
    path_updates: Vec<paths::PathUpdates>,
    #[allow(clippy::vec_box)]
    path_plans: Vec<Box<crate::PathPlan>>,
    list_set_value: FuncId,
    array_f64_target: FuncId,
    array_f64_raise: FuncId,
    array_release: FuncId,
    array_sum_f64: FuncId,
    /// Functions whose list updates depend on who holds the list (`owner_sensitive_functions`):
    /// a call to one marks the list arguments the caller still holds.
    owner_sensitive: Vec<bool>,
    /// `map_releasing_functions`, by function.
    map_releasing: Vec<bool>,
    /// Functions that take rows out of lists of rows (`collections::tracks_rows`).
    updates_rows: Vec<bool>,
    list_argsort: FuncId,
    charge_record: FuncId,
    charge_copy: FuncId,
    charge_value_clone: FuncId,
    make_tagged_value: FuncId,
    math: FuncId,
    print: FuncId,
    direct_operations: Vec<FuncId>,
    make_record: FuncId,
    capture_vm_continuation: FuncId,
    capture_vm_continuation_fixed: FuncId,
    capture_vm_continuation_int2: FuncId,
    count_guest_branch: Option<FuncId>,
    loop_safepoint: FuncId,
    frame_mark: FuncId,
    loop_safepoint_functions: Vec<bool>,
    /// Functions with loop safepoints that something calls: they note where the arena stands when
    /// they start, so a safepoint retires only what they made (see `ArenaMark`).
    frame_mark_functions: Vec<bool>,
    flush_tick: FuncId,
    make_function: FuncId,
    resolve_function: FuncId,
    higher_order: FuncId,
    /// Whether a function value may enter each function through a table lookup.
    indirect_callable: Vec<bool>,
    effect_free: Vec<bool>,
    /// Functions that print, or reach a print through calls: their loop backedges write out output
    /// that has been held back too long.
    flush_tick_functions: Vec<bool>,
    reaches_arena_allocation: Vec<bool>,
    arena_allocation_sites: std::rc::Rc<Vec<Vec<bool>>>,
    /// The word each text or byte literal and each constant is read as, by instruction.
    constant_handles: Vec<Vec<Option<i64>>>,
    constants: Arc<NativeConstants>,
    functions: Vec<Option<*const u8>>,
    result_words: Vec<usize>,
    max_result_words: usize,
    vm_call_stays_in_vm: Vec<bool>,
    /// The largest machine-stack frame of any compiled function, in bytes, from Cranelift's
    /// frame layout: what one level of native calls can take of the machine stack.
    max_frame_bytes: usize,
    /// The most captured values a closure of the program carries (`native_max_captured`).
    max_captured: usize,
    /// Whether a compiled function can reach itself: its native calls can then go as deep as the
    /// call depth limit, and the machine stack is sized from that limit (see `machine_stack`).
    recursion_compiled: bool,
    bytecode_instructions: usize,
    bytecode_blocks: usize,
    cranelift_ir_blocks: usize,
    cranelift_ir_instructions: usize,
    function_compile_profiles: Vec<NativeFunctionCompileProfile>,
    function_rejection_profiles: Vec<NativeFunctionRejectionProfile>,
    finalize_nanoseconds: u64,
}

#[derive(Debug)]
struct NativeFunctionCompileProfile {
    name: String,
    bytecode_instructions: usize,
    bytecode_blocks: usize,
    cranelift_ir_blocks: usize,
    cranelift_ir_instructions: usize,
    /// What `cold_exits` added, which the counts above leave out.
    cranelift_ir_exit_instructions: usize,
    lowering_nanoseconds: u64,
    verification_nanoseconds: u64,
    define_nanoseconds: u64,
}

impl fmt::Debug for NativeBackend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NativeBackend")
            .field("compiled_functions", &self.function_count())
            .field("bytecode_instructions", &self.bytecode_instructions)
            .field("bytecode_blocks", &self.bytecode_blocks)
            .field("cranelift_ir_blocks", &self.cranelift_ir_blocks)
            .field("cranelift_ir_instructions", &self.cranelift_ir_instructions)
            .field("function_compile_profiles", &self.function_compile_profiles)
            .field("finalize_nanoseconds", &self.finalize_nanoseconds)
            .finish()
    }
}

/// Every function a run starting at `root` can enter.
fn functions_reachable_from(artifact: &Artifact, roots: &[usize]) -> Vec<bool> {
    let mut reachable = vec![false; artifact.functions.len()];
    let mut pending = roots.to_vec();
    while let Some(index) = pending.pop() {
        if !reachable.get(index).is_some_and(|seen| !seen) {
            continue;
        }
        reachable[index] = true;
        for instruction in &artifact.functions[index].code {
            if let Op::Call(target, _)
            | Op::MakeFn(target)
            | Op::MakeClosure(target, _)
            | Op::ParallelMap(target)
            | Op::SortBy(target)
            | Op::SortByKey(target)
            | Op::SortByIntKey(target)
            | Op::MergeSortedByIntKey(target) = &instruction.op
            {
                pending.push(*target);
            }
        }
    }
    reachable
}

/// Which of the `eligible` functions are worth machine code when the program is entered at
/// `roots` only.
///
/// Machine code pays where work stays in it: in an entry, in a loop, in a recursion, in a
/// function too long for the register interpreter to run in its caller's frame, in a function
/// that is called through a value (a sort key, a closure), and in whatever those call. What is
/// left is a short function with no loop that only interpreted functions call. The interpreter
/// runs such a call in the caller's frame, so the function's machine code would be compiled,
/// at about half a millisecond each, and not run.
fn worth_compiling(artifact: &Artifact, roots: &[usize], eligible: &[bool]) -> Vec<bool> {
    let functions = &artifact.functions;
    let calls = |index: usize| {
        functions[index]
            .code
            .iter()
            .filter_map(|instruction| match instruction.op {
                Op::Call(target, _) => Some(target),
                _ => None,
            })
    };
    let recursive = recursive_functions(functions);
    let mut seeds: Vec<usize> = roots.to_vec();
    for (index, function) in functions.iter().enumerate() {
        let loops = || {
            function.code.iter().enumerate().any(|(at, instruction)| {
                matches!(instruction.op, Op::Jump(target) | Op::JumpIfFalse(target) if target <= at)
            })
        };
        if eligible[index]
            && (recursive[index]
                || function.code.len() > guion_vm_core::INLINED_CALL_INSTRUCTIONS
                || loops())
        {
            seeds.push(index);
        }
        // A function a value may name is looked for in every function: the interpreter can
        // make the value and machine code be handed it.
        for instruction in &function.code {
            if let Op::MakeFn(target)
            | Op::MakeClosure(target, _)
            | Op::ParallelMap(target)
            | Op::SortBy(target)
            | Op::SortByKey(target)
            | Op::SortByIntKey(target)
            | Op::MergeSortedByIntKey(target) = instruction.op
            {
                seeds.push(target);
            }
        }
    }
    let mut worth = vec![false; functions.len()];
    while let Some(index) = seeds.pop() {
        if index >= functions.len()
            || !eligible[index]
            || std::mem::replace(&mut worth[index], true)
        {
            continue;
        }
        seeds.extend(calls(index));
    }
    worth
}

/// The program with the code of the functions `reachable` leaves out taken away. What an entry
/// reaches is closed under calls, so none of them is ever called, and every pass over the
/// program that decides what is machine code is spared a package's worth of them. A function
/// keeps its place, its name and its types.
fn without_unreached(artifact: &Artifact, reachable: &[bool]) -> Artifact {
    let functions = artifact
        .functions
        .iter()
        .zip(reachable)
        .map(|(function, reached)| {
            if *reached {
                return function.clone();
            }
            Function {
                name: function.name.clone(),
                parameters: function.parameters.clone(),
                result: function.result.clone(),
                local_count: function.parameters.len(),
                code: Vec::new(),
            }
        })
        .collect();
    Artifact {
        format_version: artifact.format_version,
        build_metadata: None,
        compiled_source_sha256: None,
        source_name: String::new(),
        sources: Vec::new(),
        entry: artifact.entry.clone(),
        functions,
        externals: artifact.externals.clone(),
        records: artifact.records.clone(),
    }
}

/// The artifact with a `Map[Int, T]` written as the `Map[Text, T]` it is at run time, as the
/// verifier reads it: the two are one type to machine code.
fn erased_maps(artifact: &Artifact) -> std::borrow::Cow<'_, Artifact> {
    if artifact.uses_int_map() {
        std::borrow::Cow::Owned(artifact.without_int_maps())
    } else {
        std::borrow::Cow::Borrowed(artifact)
    }
}

impl NativeBackend {
    pub(crate) fn compile(
        artifact: &Artifact,
        symbols: NativeSymbols,
        profile_guest_branches: bool,
        roots: Option<&[usize]>,
        limits: &guion_vm_core::VmLimits,
    ) -> Option<Self> {
        let reachable = roots.map(|roots| functions_reachable_from(artifact, roots));
        let reached = reachable
            .as_ref()
            .filter(|reachable| reachable.contains(&false))
            .map(|reachable| without_unreached(artifact, reachable));
        let (stepped, path_updates) =
            paths::step_updates(erased_maps(reached.as_ref().unwrap_or(artifact)));
        let artifact = &*stepped;
        // Dropped before the functions are.
        let _kept = KeptAnalyses::new();
        let (mut eligible, mut rejection_profiles) = native_eligibility_report(
            artifact,
            cfg!(feature = "native-value-bridge"),
            limits,
            &path_updates,
        );
        // Compiling costs far more than most library functions a program imports but never
        // calls would ever return. The reachable set is closed under calls, so what remains
        // eligible can still call everything it needs.
        if let Some(reachable) = reachable {
            for ((function, rejection), reached) in eligible
                .iter_mut()
                .zip(&mut rejection_profiles)
                .zip(reachable)
            {
                *function &= reached;
                if !reached {
                    *rejection = None;
                }
            }
        }
        // An entry the interpreter runs calls its small helpers in its own frame, so machine
        // code for them is compiled and never run.
        if let Some(roots) = roots {
            let worth = worth_compiling(artifact, roots, &eligible);
            for (((eligible, rejection), worth), function) in eligible
                .iter_mut()
                .zip(&mut rejection_profiles)
                .zip(worth)
                .zip(&artifact.functions)
            {
                if *eligible && !worth {
                    *eligible = false;
                    *rejection = Some(NativeFunctionRejectionProfile {
                        name: function.name.clone(),
                        reason_code: "small_interpreted_callee".into(),
                        reason: "a short function with no loop that only functions the interpreter runs call; the interpreter runs it in its caller's frame, and compiling it would cost more than it returns".into(),
                        blocking_instruction: None,
                        blocking_callee: None,
                    });
                }
            }
        }
        if !eligible.iter().any(|eligible| *eligible) {
            return None;
        }
        // The constants the compiled functions use are laid out once, here.
        let mut constants = NativeConstants::literals(artifact);
        let mut constant_handles = native_constant_handles(artifact);
        for ((function, handles), eligible) in artifact
            .functions
            .iter()
            .zip(&mut constant_handles)
            .zip(&eligible)
        {
            if !eligible {
                continue;
            }
            for (instruction, handle) in function.code.iter().zip(handles) {
                if let Op::Constant(constant) = &instruction.op {
                    *handle = constants.add(&constant.value, &constant.ty, &artifact.records);
                }
            }
        }
        // Windows commits a thread's stack one guard page at a time, so a frame larger than a page
        // must touch each page in order: without probes a large function's first store lands past
        // the guard page and the process ends with an access violation. (Unix grows or maps the
        // whole stack, and `machine_stack` commits its own in full.)
        let flags: &[(&str, &str)] = if cfg!(windows) {
            &[
                ("enable_probestack", "true"),
                ("probestack_strategy", "inline"),
            ]
        } else {
            &[]
        };
        let mut builder = JITBuilder::with_flags(flags, default_libcall_names()).ok()?;
        // Set when the memory for machine code is full.
        let ran_out = Arc::new(AtomicBool::new(false));
        #[cfg(all(target_arch = "x86_64", any(unix, windows)))]
        builder.memory_provider(Box::new(super::near_memory::NearMemory::new(
            ran_out.clone(),
        )?));
        builder.symbol("guion_reserve_fuel", symbols.reserve_fuel);
        builder.symbol("guion_release_fuel", symbols.release_fuel);
        builder.symbol("guion_poll_cancellation", symbols.poll_cancellation);
        builder.symbol("guion_make_list", symbols.make_list);
        builder.symbol("guion_list_set_float_copy", symbols.list_set_float_copy);
        builder.symbol("guion_list_set_int_copy", symbols.list_set_int_copy);
        builder.symbol("guion_list_set_bool_copy", symbols.list_set_bool_copy);
        builder.symbol("guion_list_set_float_local", symbols.list_set_float_local);
        builder.symbol("guion_list_set_int_local", symbols.list_set_int_local);
        builder.symbol("guion_list_set_bool_local", symbols.list_set_bool_local);
        builder.symbol("guion_list_push", symbols.list_push);
        builder.symbol("guion_list_push_value", symbols.list_push_value);
        builder.symbol(
            "guion_list_push_local_counted",
            symbols.list_push_local_counted,
        );
        builder.symbol("guion_list_set_value", symbols.list_set_value);
        for ((name, _), address) in COLLECTION_HELPERS.into_iter().zip(symbols.collections) {
            builder.symbol(format!("guion_collection_{name}"), address);
        }
        builder.symbol("guion_array_f64_target", symbols.array_f64_target);
        builder.symbol("guion_array_f64_raise", symbols.array_f64_raise);
        builder.symbol("guion_array_release", symbols.array_release);
        builder.symbol("guion_array_sum_f64", symbols.array_sum_f64);
        builder.symbol("guion_list_argsort", symbols.list_argsort);
        builder.symbol("guion_charge_record", symbols.charge_record);
        builder.symbol("guion_charge_copy", symbols.charge_copy);
        builder.symbol("guion_charge_value_clone", symbols.charge_value_clone);
        builder.symbol("guion_make_tagged_value", symbols.make_tagged_value);
        builder.symbol("guion_math", symbols.math);
        builder.symbol("guion_print", symbols.print);
        for (name, address) in NATIVE_DIRECT_OPERATION_NAMES
            .into_iter()
            .zip(symbols.direct_operations)
        {
            builder.symbol(format!("guion_direct_{name}"), address);
        }
        builder.symbol("guion_make_record", symbols.make_record);
        builder.symbol(
            "guion_capture_vm_continuation",
            symbols.capture_vm_continuation,
        );
        builder.symbol(
            "guion_capture_vm_continuation_fixed",
            symbols.capture_vm_continuation_fixed,
        );
        builder.symbol(
            "guion_capture_vm_continuation_int2",
            symbols.capture_vm_continuation_int2,
        );
        if profile_guest_branches {
            builder.symbol("guion_count_guest_branch", symbols.count_guest_branch);
        }
        builder.symbol("guion_loop_safepoint", symbols.loop_safepoint);
        builder.symbol("guion_frame_mark", symbols.frame_mark);
        builder.symbol("guion_flush_tick", symbols.flush_tick);
        builder.symbol("guion_make_function", symbols.make_function);
        builder.symbol("guion_resolve_function", symbols.resolve_function);
        builder.symbol("guion_higher_order", symbols.higher_order);
        let mut module = JITModule::new(builder);
        let pointer_type = module.target_config().pointer_type();
        if pointer_type != types::I64 {
            return None;
        }
        let mut reserve_signature = Signature::new(module.target_config().default_call_conv);
        reserve_signature.params.push(AbiParam::new(pointer_type));
        reserve_signature.params.push(AbiParam::new(types::I64));
        reserve_signature.returns.push(AbiParam::new(types::I64));
        let reserve_fuel_id = module
            .declare_function("guion_reserve_fuel", Linkage::Import, &reserve_signature)
            .ok()?;
        let mut release_signature = Signature::new(module.target_config().default_call_conv);
        release_signature.params.push(AbiParam::new(pointer_type));
        release_signature.params.push(AbiParam::new(types::I64));
        let release_fuel_id = module
            .declare_function("guion_release_fuel", Linkage::Import, &release_signature)
            .ok()?;
        let mut cancel_signature = Signature::new(module.target_config().default_call_conv);
        cancel_signature.params.push(AbiParam::new(pointer_type));
        cancel_signature.returns.push(AbiParam::new(types::I32));
        let poll_cancellation_id = module
            .declare_function(
                "guion_poll_cancellation",
                Linkage::Import,
                &cancel_signature,
            )
            .ok()?;
        let mut make_list_signature = Signature::new(module.target_config().default_call_conv);
        make_list_signature.params.push(AbiParam::new(pointer_type));
        make_list_signature.params.push(AbiParam::new(pointer_type));
        make_list_signature.params.push(AbiParam::new(types::I64));
        make_list_signature.params.push(AbiParam::new(types::I64));
        make_list_signature.params.push(AbiParam::new(types::I64));
        make_list_signature
            .returns
            .push(AbiParam::new(pointer_type));
        let make_list_id = module
            .declare_function("guion_make_list", Linkage::Import, &make_list_signature)
            .ok()?;
        let mut list_set_signature = Signature::new(module.target_config().default_call_conv);
        list_set_signature.params.push(AbiParam::new(pointer_type));
        list_set_signature.params.push(AbiParam::new(pointer_type));
        list_set_signature.params.push(AbiParam::new(types::I64));
        list_set_signature.params.push(AbiParam::new(types::I64));
        list_set_signature.returns.push(AbiParam::new(pointer_type));
        let list_set_float_copy_id = module
            .declare_function(
                "guion_list_set_float_copy",
                Linkage::Import,
                &list_set_signature,
            )
            .ok()?;
        let list_set_int_copy_id = module
            .declare_function(
                "guion_list_set_int_copy",
                Linkage::Import,
                &list_set_signature,
            )
            .ok()?;
        let list_set_bool_copy_id = module
            .declare_function(
                "guion_list_set_bool_copy",
                Linkage::Import,
                &list_set_signature,
            )
            .ok()?;
        let list_set_float_local_id = module
            .declare_function(
                "guion_list_set_float_local",
                Linkage::Import,
                &list_set_signature,
            )
            .ok()?;
        let list_set_int_local_id = module
            .declare_function(
                "guion_list_set_int_local",
                Linkage::Import,
                &list_set_signature,
            )
            .ok()?;
        let list_set_bool_local_id = module
            .declare_function(
                "guion_list_set_bool_local",
                Linkage::Import,
                &list_set_signature,
            )
            .ok()?;
        let mut list_push_signature = Signature::new(module.target_config().default_call_conv);
        list_push_signature.params.push(AbiParam::new(pointer_type));
        list_push_signature.params.push(AbiParam::new(pointer_type));
        list_push_signature.params.push(AbiParam::new(types::I64));
        list_push_signature.params.push(AbiParam::new(types::I64));
        list_push_signature.returns.push(AbiParam::new(types::I64));
        let list_push_id = module
            .declare_function("guion_list_push", Linkage::Import, &list_push_signature)
            .ok()?;
        // (arena, list, value, kind, held) -> list, and (arena, list, index, value, kind, held).
        let mut list_push_value_signature =
            Signature::new(module.target_config().default_call_conv);
        list_push_value_signature
            .params
            .push(AbiParam::new(pointer_type));
        for _ in 0..4 {
            list_push_value_signature
                .params
                .push(AbiParam::new(types::I64));
        }
        list_push_value_signature
            .returns
            .push(AbiParam::new(types::I64));
        let list_push_value_id = module
            .declare_function(
                "guion_list_push_value",
                Linkage::Import,
                &list_push_value_signature,
            )
            .ok()?;
        // The same shape: (arena, list, value, kind, held) -> list.
        let list_push_local_counted_id = module
            .declare_function(
                "guion_list_push_local_counted",
                Linkage::Import,
                &list_push_value_signature,
            )
            .ok()?;
        let collection_helpers = COLLECTION_HELPERS
            .iter()
            .map(|(name, words)| {
                let mut signature = Signature::new(module.target_config().default_call_conv);
                signature.params.push(AbiParam::new(pointer_type));
                for _ in 0..*words {
                    signature.params.push(AbiParam::new(types::I64));
                }
                signature.returns.push(AbiParam::new(types::I64));
                module
                    .declare_function(
                        &format!("guion_collection_{name}"),
                        Linkage::Import,
                        &signature,
                    )
                    .ok()
            })
            .collect::<Option<Vec<_>>>()?;
        let mut list_set_value_signature = Signature::new(module.target_config().default_call_conv);
        list_set_value_signature
            .params
            .push(AbiParam::new(pointer_type));
        for _ in 0..5 {
            list_set_value_signature
                .params
                .push(AbiParam::new(types::I64));
        }
        list_set_value_signature
            .returns
            .push(AbiParam::new(types::I64));
        let list_set_value_id = module
            .declare_function(
                "guion_list_set_value",
                Linkage::Import,
                &list_set_value_signature,
            )
            .ok()?;
        // (arena, i64 x count) -> i64, for the array helpers of machine code's own kernel loops.
        let arena_words_signature = |count: usize| {
            let mut signature = Signature::new(module.target_config().default_call_conv);
            signature.params.push(AbiParam::new(pointer_type));
            for _ in 0..count {
                signature.params.push(AbiParam::new(types::I64));
            }
            signature.returns.push(AbiParam::new(types::I64));
            signature
        };
        let array_f64_target_signature = arena_words_signature(3);
        let array_release_signature = arena_words_signature(2);
        let array_f64_target_id = module
            .declare_function(
                "guion_array_f64_target",
                Linkage::Import,
                &array_f64_target_signature,
            )
            .ok()?;
        let array_f64_raise_id = module
            .declare_function(
                "guion_array_f64_raise",
                Linkage::Import,
                &array_f64_target_signature,
            )
            .ok()?;
        let array_release_id = module
            .declare_function(
                "guion_array_release",
                Linkage::Import,
                &array_release_signature,
            )
            .ok()?;
        let mut array_sum_f64_signature = Signature::new(module.target_config().default_call_conv);
        array_sum_f64_signature
            .params
            .push(AbiParam::new(pointer_type));
        array_sum_f64_signature
            .params
            .push(AbiParam::new(types::I64));
        array_sum_f64_signature
            .returns
            .push(AbiParam::new(types::F64));
        let array_sum_f64_id = module
            .declare_function(
                "guion_array_sum_f64",
                Linkage::Import,
                &array_sum_f64_signature,
            )
            .ok()?;
        let mut list_argsort_signature = Signature::new(module.target_config().default_call_conv);
        list_argsort_signature
            .params
            .push(AbiParam::new(pointer_type));
        for _ in 0..4 {
            list_argsort_signature
                .params
                .push(AbiParam::new(types::I64));
        }
        list_argsort_signature
            .params
            .push(AbiParam::new(pointer_type));
        list_argsort_signature
            .returns
            .push(AbiParam::new(types::I64));
        let list_argsort_id = module
            .declare_function(
                "guion_list_argsort",
                Linkage::Import,
                &list_argsort_signature,
            )
            .ok()?;
        let mut charge_record_signature = Signature::new(module.target_config().default_call_conv);
        charge_record_signature
            .params
            .push(AbiParam::new(pointer_type));
        charge_record_signature
            .params
            .push(AbiParam::new(types::I64));
        charge_record_signature
            .returns
            .push(AbiParam::new(types::I32));
        let charge_record_id = module
            .declare_function(
                "guion_charge_record",
                Linkage::Import,
                &charge_record_signature,
            )
            .ok()?;
        let charge_copy_id = module
            .declare_function(
                "guion_charge_copy",
                Linkage::Import,
                &charge_record_signature,
            )
            .ok()?;
        let charge_value_clone_id = module
            .declare_function(
                "guion_charge_value_clone",
                Linkage::Import,
                &charge_record_signature,
            )
            .ok()?;
        let mut make_tagged_value_signature =
            Signature::new(module.target_config().default_call_conv);
        make_tagged_value_signature
            .params
            .push(AbiParam::new(pointer_type));
        make_tagged_value_signature
            .params
            .push(AbiParam::new(types::I64));
        make_tagged_value_signature
            .params
            .push(AbiParam::new(types::I64));
        make_tagged_value_signature
            .params
            .push(AbiParam::new(types::I64));
        make_tagged_value_signature
            .returns
            .push(AbiParam::new(types::I64));
        let make_tagged_value_id = module
            .declare_function(
                "guion_make_tagged_value",
                Linkage::Import,
                &make_tagged_value_signature,
            )
            .ok()?;
        let mut math_signature = Signature::new(module.target_config().default_call_conv);
        math_signature.params.push(AbiParam::new(types::I64));
        math_signature.params.push(AbiParam::new(types::F64));
        math_signature.params.push(AbiParam::new(types::F64));
        math_signature.returns.push(AbiParam::new(types::F64));
        let math_id = module
            .declare_function("guion_math", Linkage::Import, &math_signature)
            .ok()?;
        let mut print_signature = Signature::new(module.target_config().default_call_conv);
        print_signature.params.push(AbiParam::new(pointer_type));
        print_signature.params.push(AbiParam::new(types::I64));
        print_signature.params.push(AbiParam::new(types::I64));
        print_signature.returns.push(AbiParam::new(types::I32));
        let print_id = module
            .declare_function("guion_print", Linkage::Import, &print_signature)
            .ok()?;
        let mut direct_signature = Signature::new(module.target_config().default_call_conv);
        direct_signature.params.push(AbiParam::new(pointer_type));
        for _ in 0..20 {
            direct_signature.params.push(AbiParam::new(types::I64));
        }
        direct_signature.params.push(AbiParam::new(pointer_type));
        direct_signature.returns.push(AbiParam::new(types::I32));
        let direct_operations = NATIVE_DIRECT_OPERATION_NAMES
            .iter()
            .map(|name| {
                module
                    .declare_function(
                        &format!("guion_direct_{name}"),
                        Linkage::Import,
                        &direct_signature,
                    )
                    .ok()
            })
            .collect::<Option<Vec<_>>>()?;
        let mut make_record_signature = Signature::new(module.target_config().default_call_conv);
        make_record_signature
            .params
            .push(AbiParam::new(pointer_type));
        make_record_signature.params.push(AbiParam::new(types::I64));
        make_record_signature.params.push(AbiParam::new(types::I64));
        make_record_signature.params.push(AbiParam::new(types::I64));
        make_record_signature
            .params
            .push(AbiParam::new(pointer_type));
        make_record_signature
            .params
            .push(AbiParam::new(pointer_type));
        make_record_signature.params.push(AbiParam::new(types::I64));
        make_record_signature.params.push(AbiParam::new(types::I64));
        make_record_signature
            .params
            .push(AbiParam::new(pointer_type));
        make_record_signature
            .returns
            .push(AbiParam::new(types::I32));
        let make_record_id = module
            .declare_function("guion_make_record", Linkage::Import, &make_record_signature)
            .ok()?;
        let mut continuation_signature = Signature::new(module.target_config().default_call_conv);
        continuation_signature
            .params
            .push(AbiParam::new(pointer_type));
        continuation_signature
            .params
            .push(AbiParam::new(types::I64));
        continuation_signature
            .params
            .push(AbiParam::new(types::I64));
        continuation_signature
            .params
            .push(AbiParam::new(types::I64));
        continuation_signature
            .params
            .push(AbiParam::new(pointer_type));
        continuation_signature
            .params
            .push(AbiParam::new(types::I64));
        continuation_signature
            .params
            .push(AbiParam::new(pointer_type));
        continuation_signature
            .params
            .push(AbiParam::new(types::I64));
        continuation_signature
            .params
            .push(AbiParam::new(types::I64));
        continuation_signature
            .returns
            .push(AbiParam::new(types::I32));
        let capture_vm_continuation_id = module
            .declare_function(
                "guion_capture_vm_continuation",
                Linkage::Import,
                &continuation_signature,
            )
            .ok()?;
        let mut fixed_continuation_signature =
            Signature::new(module.target_config().default_call_conv);
        fixed_continuation_signature
            .params
            .push(AbiParam::new(pointer_type));
        for _ in 0..9 {
            fixed_continuation_signature
                .params
                .push(AbiParam::new(types::I64));
        }
        fixed_continuation_signature
            .returns
            .push(AbiParam::new(types::I32));
        let capture_vm_continuation_fixed_id = module
            .declare_function(
                "guion_capture_vm_continuation_fixed",
                Linkage::Import,
                &fixed_continuation_signature,
            )
            .ok()?;
        let mut int2_continuation_signature =
            Signature::new(module.target_config().default_call_conv);
        int2_continuation_signature
            .params
            .push(AbiParam::new(pointer_type));
        for _ in 0..6 {
            int2_continuation_signature
                .params
                .push(AbiParam::new(types::I64));
        }
        int2_continuation_signature
            .returns
            .push(AbiParam::new(types::I32));
        let capture_vm_continuation_int2_id = module
            .declare_function(
                "guion_capture_vm_continuation_int2",
                Linkage::Import,
                &int2_continuation_signature,
            )
            .ok()?;
        let mut loop_safepoint_signature = Signature::new(module.target_config().default_call_conv);
        loop_safepoint_signature
            .params
            .push(AbiParam::new(pointer_type));
        loop_safepoint_signature
            .params
            .push(AbiParam::new(pointer_type));
        loop_safepoint_signature
            .params
            .push(AbiParam::new(types::I64));
        loop_safepoint_signature
            .params
            .push(AbiParam::new(types::I64));
        loop_safepoint_signature
            .params
            .push(AbiParam::new(pointer_type));
        loop_safepoint_signature
            .returns
            .push(AbiParam::new(types::I32));
        let mut frame_mark_signature = Signature::new(module.target_config().default_call_conv);
        frame_mark_signature
            .params
            .push(AbiParam::new(pointer_type));
        frame_mark_signature
            .params
            .push(AbiParam::new(pointer_type));
        let frame_mark_id = module
            .declare_function("guion_frame_mark", Linkage::Import, &frame_mark_signature)
            .ok()?;
        let mut flush_tick_signature = Signature::new(module.target_config().default_call_conv);
        flush_tick_signature
            .params
            .push(AbiParam::new(pointer_type));
        flush_tick_signature.returns.push(AbiParam::new(types::I32));
        let flush_tick_id = module
            .declare_function("guion_flush_tick", Linkage::Import, &flush_tick_signature)
            .ok()?;
        let loop_safepoint_id = module
            .declare_function(
                "guion_loop_safepoint",
                Linkage::Import,
                &loop_safepoint_signature,
            )
            .ok()?;
        let count_guest_branch_id = if profile_guest_branches {
            let mut signature = Signature::new(module.target_config().default_call_conv);
            signature.params.push(AbiParam::new(pointer_type));
            Some(
                module
                    .declare_function("guion_count_guest_branch", Linkage::Import, &signature)
                    .ok()?,
            )
        } else {
            None
        };
        let mut make_function_signature = Signature::new(module.target_config().default_call_conv);
        make_function_signature
            .params
            .push(AbiParam::new(pointer_type));
        for _ in 0..4 {
            make_function_signature
                .params
                .push(AbiParam::new(types::I64));
        }
        make_function_signature
            .returns
            .push(AbiParam::new(types::I64));
        let make_function_id = module
            .declare_function(
                "guion_make_function",
                Linkage::Import,
                &make_function_signature,
            )
            .ok()?;
        let mut resolve_function_signature =
            Signature::new(module.target_config().default_call_conv);
        resolve_function_signature
            .params
            .push(AbiParam::new(pointer_type));
        for _ in 0..3 {
            resolve_function_signature
                .params
                .push(AbiParam::new(types::I64));
        }
        resolve_function_signature
            .params
            .push(AbiParam::new(pointer_type));
        resolve_function_signature
            .params
            .push(AbiParam::new(pointer_type));
        resolve_function_signature
            .returns
            .push(AbiParam::new(types::I64));
        let resolve_function_id = module
            .declare_function(
                "guion_resolve_function",
                Linkage::Import,
                &resolve_function_signature,
            )
            .ok()?;
        // arena, kind, list, initial, function, depth, types, site, released fuel, output words
        let mut higher_order_signature = Signature::new(module.target_config().default_call_conv);
        higher_order_signature
            .params
            .push(AbiParam::new(pointer_type));
        for _ in 0..8 {
            higher_order_signature
                .params
                .push(AbiParam::new(types::I64));
        }
        higher_order_signature
            .params
            .push(AbiParam::new(pointer_type));
        higher_order_signature
            .returns
            .push(AbiParam::new(types::I64));
        let higher_order_id = module
            .declare_function(
                "guion_higher_order",
                Linkage::Import,
                &higher_order_signature,
            )
            .ok()?;
        let mut backend = Self {
            module: ModuleMemory::new(module),
            reserve_fuel: reserve_fuel_id,
            release_fuel: release_fuel_id,
            poll_cancellation: poll_cancellation_id,
            make_list: make_list_id,
            list_set_float_copy: list_set_float_copy_id,
            list_set_int_copy: list_set_int_copy_id,
            list_set_bool_copy: list_set_bool_copy_id,
            list_set_float_local: list_set_float_local_id,
            list_set_int_local: list_set_int_local_id,
            list_set_bool_local: list_set_bool_local_id,
            list_push: list_push_id,
            list_push_value: list_push_value_id,
            list_push_local_counted: list_push_local_counted_id,
            collection_helpers,
            path_updates,
            path_plans: Vec::new(),
            list_set_value: list_set_value_id,
            array_f64_target: array_f64_target_id,
            array_f64_raise: array_f64_raise_id,
            array_release: array_release_id,
            array_sum_f64: array_sum_f64_id,
            owner_sensitive: owner_sensitive_functions(&artifact.functions),
            map_releasing: map_releasing_functions(&artifact.functions),
            updates_rows: artifact
                .functions
                .iter()
                .map(|function| collections::tracks_rows(function, &artifact.functions))
                .collect(),
            list_argsort: list_argsort_id,
            charge_record: charge_record_id,
            charge_copy: charge_copy_id,
            charge_value_clone: charge_value_clone_id,
            make_tagged_value: make_tagged_value_id,
            math: math_id,
            print: print_id,
            direct_operations,
            make_record: make_record_id,
            capture_vm_continuation: capture_vm_continuation_id,
            capture_vm_continuation_fixed: capture_vm_continuation_fixed_id,
            capture_vm_continuation_int2: capture_vm_continuation_int2_id,
            count_guest_branch: count_guest_branch_id,
            loop_safepoint: loop_safepoint_id,
            frame_mark: frame_mark_id,
            loop_safepoint_functions: loop_safepoint_functions(artifact),
            frame_mark_functions: frame_mark_functions(artifact),
            flush_tick: flush_tick_id,
            make_function: make_function_id,
            resolve_function: resolve_function_id,
            higher_order: higher_order_id,
            effect_free: effect_free_functions(artifact),
            indirect_callable: vec![false; artifact.functions.len()],
            flush_tick_functions: functions_reaching_native_arena_allocations(
                artifact,
                &print_sites(artifact),
            ),
            reaches_arena_allocation: functions_reaching_native_arena_allocations(
                artifact,
                &native_arena_allocation_sites_with(artifact, true),
            ),
            arena_allocation_sites: native_arena_allocation_sites_with(artifact, true),
            constant_handles,
            constants: Arc::new(constants),
            functions: vec![None; artifact.functions.len()],
            result_words: artifact
                .functions
                .iter()
                .map(|function| {
                    native_result_types(&function.result, &artifact.records)
                        .map_or(1, |fields| fields.len())
                })
                .collect(),
            max_result_words: artifact
                .functions
                .iter()
                .filter_map(|function| native_result_types(&function.result, &artifact.records))
                .map(|fields| fields.len())
                .max()
                .unwrap_or(1)
                .max(1),
            vm_call_stays_in_vm: functions_reaching_native_host_callbacks(artifact),
            max_frame_bytes: 0,
            max_captured: native_max_captured(artifact),
            recursion_compiled: false,
            bytecode_instructions: 0,
            bytecode_blocks: 0,
            cranelift_ir_blocks: 0,
            cranelift_ir_instructions: 0,
            function_compile_profiles: Vec::new(),
            function_rejection_profiles: Vec::new(),
            finalize_nanoseconds: 0,
        };
        let pointer_type = backend.module.target_config().pointer_type();
        let mut native_signature = Signature::new(backend.module.target_config().default_call_conv);
        native_signature.params.push(AbiParam::new(pointer_type));
        native_signature.params.push(AbiParam::new(pointer_type));
        native_signature.params.push(AbiParam::new(pointer_type));
        native_signature.params.push(AbiParam::new(types::I64));
        native_signature.params.push(AbiParam::new(types::I64));
        native_signature.params.push(AbiParam::new(pointer_type));
        native_signature.params.push(AbiParam::new(pointer_type));
        native_signature.returns.push(AbiParam::new(types::I32));
        let mut function_ids = vec![None; artifact.functions.len()];
        // A function that is exactly `Load 0..n; <host operation>; Return` is run by the
        // interpreter without cloning its arguments when a call instruction reaches it, and with
        // the ordinary body (clones charged) when it is entered any other way: through a function
        // value, by a higher-order operation, or by the host. Direct native calls enter a second
        // copy of such a function that charges no clone; every other entry uses the first.
        let mut direct_ids = vec![None; artifact.functions.len()];
        for (index, function) in artifact.functions.iter().enumerate() {
            if !eligible[index] {
                continue;
            }
            if guion_vm_core::forwarded_host_operation(function).is_some() {
                direct_ids[index] = backend
                    .module
                    .declare_function(
                        &format!("guion_native_{index}_direct"),
                        Linkage::Local,
                        &native_signature,
                    )
                    .ok();
            }
            function_ids[index] = backend
                .module
                .declare_function(
                    &format!("guion_native_{index}"),
                    Linkage::Local,
                    &native_signature,
                )
                .ok();
            if function_ids[index].is_none() {
                rejection_profiles[index] = Some(NativeFunctionRejectionProfile {
                    name: artifact.functions[index].name.clone(),
                    reason_code: "native_declaration_failed".into(),
                    reason: "Cranelift could not declare the native function".into(),
                    blocking_instruction: None,
                    blocking_callee: None,
                });
            }
        }
        for (index, function) in artifact.functions.iter().enumerate() {
            if function_ids[index].is_some() {
                let compiled = backend
                    .compile_function(
                        index,
                        function,
                        (&function_ids, &direct_ids),
                        false,
                        &artifact.functions,
                        &artifact.records,
                        backend.max_result_words,
                    )
                    .and_then(|profile| {
                        if direct_ids[index].is_some() {
                            backend.compile_function(
                                index,
                                function,
                                (&function_ids, &direct_ids),
                                true,
                                &artifact.functions,
                                &artifact.records,
                                backend.max_result_words,
                            )?;
                        }
                        Ok(profile)
                    });
                match compiled {
                    Ok(profile) => {
                        backend.bytecode_instructions += profile.bytecode_instructions;
                        backend.bytecode_blocks += profile.bytecode_blocks;
                        backend.cranelift_ir_blocks += profile.cranelift_ir_blocks;
                        backend.cranelift_ir_instructions += profile.cranelift_ir_instructions;
                        backend.function_compile_profiles.push(profile);
                    }
                    Err(error) => {
                        function_ids[index] = None;
                        rejection_profiles[index] = Some(NativeFunctionRejectionProfile {
                            name: function.name.clone(),
                            reason_code: "native_lowering_failed".into(),
                            reason: error,
                            blocking_instruction: None,
                            blocking_callee: None,
                        });
                    }
                }
            }
        }
        // A function without room has callers already compiled, so the program runs in the VM.
        if ran_out.load(Ordering::Relaxed) {
            return None;
        }
        let finalize_start = Instant::now();
        backend.module.finalize_definitions().ok()?;
        backend.finalize_nanoseconds =
            finalize_start.elapsed().as_nanos().min(u64::MAX as u128) as u64;
        let recursive = recursive_functions(&artifact.functions);
        for (index, function_id) in function_ids.into_iter().enumerate() {
            if let Some(function_id) = function_id {
                backend.functions[index] = Some(backend.module.get_finalized_function(function_id));
                backend.recursion_compiled |= recursive[index];
            }
        }
        // A function value enters a function through a table lookup. A function that decides
        // by who holds a list it was handed (`owner_sensitive`) is entered that way too: a call
        // through a function value marks the list arguments its caller still holds, as a direct
        // call does. Direct calls to functions that set an item in place stay in the VM, and so
        // do these. A function that appends to a list local of its own has
        // machine code only when it is proven to own that list (see `list_local_is_exclusive`),
        // and that proof does not depend on who calls it, so it is entered the same way.
        for (index, function) in artifact.functions.iter().enumerate() {
            backend.indirect_callable[index] = backend.functions[index].is_some()
                && !function.code.iter().any(|instruction| {
                    matches!(instruction.op, Op::ListSetLocal(_) | Op::JsonPushLocal(_))
                });
        }
        if backend.functions.iter().any(Option::is_some) {
            backend.function_rejection_profiles =
                rejection_profiles.into_iter().flatten().collect();
            Some(backend)
        } else {
            None
        }
    }

    pub(crate) fn function_count(&self) -> usize {
        self.functions
            .iter()
            .filter(|function| function.is_some())
            .count()
    }

    pub(crate) fn bytecode_instruction_count(&self) -> usize {
        self.bytecode_instructions
    }

    pub(crate) fn bytecode_block_count(&self) -> usize {
        self.bytecode_blocks
    }

    pub(crate) fn cranelift_ir_block_count(&self) -> usize {
        self.cranelift_ir_blocks
    }

    pub(crate) fn cranelift_ir_instruction_count(&self) -> usize {
        self.cranelift_ir_instructions
    }

    pub(crate) fn compile_profile_json(&self) -> guion_json::Value {
        let functions: Vec<_> = self
            .function_compile_profiles
            .iter()
            .map(|profile| {
                guion_json::json!({
                    "name": profile.name,
                    "bytecode_instructions": profile.bytecode_instructions,
                    "bytecode_blocks": profile.bytecode_blocks,
                    "cranelift_ir_blocks": profile.cranelift_ir_blocks,
                    "cranelift_ir_instructions": profile.cranelift_ir_instructions,
                    "cranelift_ir_exit_instructions": profile.cranelift_ir_exit_instructions,
                    "lowering_nanoseconds": profile.lowering_nanoseconds,
                    "verification_nanoseconds": profile.verification_nanoseconds,
                    "define_nanoseconds": profile.define_nanoseconds
                })
            })
            .collect();
        guion_json::json!({
            "functions": functions,
            "rejected_functions": self.function_rejection_profiles.iter().map(|profile| {
                guion_json::json!({
                    "name": profile.name,
                    "reason_code": profile.reason_code,
                    "reason": profile.reason,
                    "blocking_instruction": profile.blocking_instruction,
                    "blocking_callee": profile.blocking_callee
                })
            }).collect::<Vec<_>>(),
            "finalize_nanoseconds": self.finalize_nanoseconds
        })
    }

    pub(crate) fn eligibility_profile_json(
        artifact: &Artifact,
        limits: &guion_vm_core::VmLimits,
    ) -> guion_json::Value {
        let (stepped, path_updates) = paths::step_updates(erased_maps(artifact));
        let (_, rejected) = native_eligibility_report(
            &stepped,
            cfg!(feature = "native-value-bridge"),
            limits,
            &path_updates,
        );
        guion_json::json!({
            "functions": [],
            "rejected_functions": rejected.into_iter().flatten().map(|profile| {
                guion_json::json!({
                    "name": profile.name,
                    "reason_code": profile.reason_code,
                    "reason": profile.reason,
                    "blocking_instruction": profile.blocking_instruction,
                    "blocking_callee": profile.blocking_callee
                })
            }).collect::<Vec<_>>(),
            "finalize_nanoseconds": 0
        })
    }

    pub(crate) fn compiled_function_names(&self, artifact: &Artifact) -> Vec<String> {
        self.functions
            .iter()
            .enumerate()
            .filter_map(|(index, function)| {
                function
                    .as_ref()
                    .map(|_| artifact.functions[index].name.clone())
            })
            .collect()
    }

    /// The compiled code, which takes over the module: the backend keeps only what it knows
    /// about the compilation.
    pub(crate) fn shared_code(&mut self) -> Arc<NativeCode> {
        let module = std::mem::replace(&mut self.module, ModuleMemory(None));
        Arc::new(NativeCode {
            _pages: CodePages(std::sync::Mutex::new(module)),
            _path_plans: std::mem::take(&mut self.path_plans),
            functions: self
                .functions
                .iter()
                .map(|function| function.map(|pointer| pointer as usize))
                .collect(),
            indirect_callable: self.indirect_callable.clone(),
            effect_free: self.effect_free.clone(),
            result_words: self.result_words.clone(),
            max_result_words: self.max_result_words,
            vm_call_stays_in_vm: self.vm_call_stays_in_vm.clone(),
            owner_sensitive: self.owner_sensitive.clone(),
            map_releasing: self.map_releasing.clone(),
            updates_rows: self.updates_rows.clone(),
            constants: Arc::clone(&self.constants),
            level_stack_bytes: if self.recursion_compiled {
                self.max_frame_bytes
            } else {
                0
            },
            own_stack_above_limit: if self.recursion_compiled {
                MAX_NATIVE_RECURSION_DEPTH
            } else {
                usize::MAX
            },
            max_frame_bytes: self.max_frame_bytes,
            max_captured: self.max_captured,
        })
    }
}

impl NativeBackend {
    #[allow(clippy::too_many_arguments)]
    fn compile_function(
        &mut self,
        index: usize,
        function: &Function,
        (function_ids, direct_ids): (&[Option<FuncId>], &[Option<FuncId>]),
        direct_entry: bool,
        all_functions: &[Function],
        records: &[guion_model::RecordDefinition],
        max_result_words: usize,
    ) -> Result<NativeFunctionCompileProfile, String> {
        let count_guest_branch = self.count_guest_branch;
        let lowering_start = Instant::now();
        let mut blocking_ip = None;
        let type_states = infer_native_types(function, all_functions, records, &mut blocking_ip)
            .ok_or_else(|| "unsupported types or control flow".to_owned())?;
        // Whether some push to a list local here is decided at run time (`Op::ListPushLocal` on
        // a list not proven to be held by that local alone).
        let counted_pushes = function.code.iter().any(|instruction| {
            matches!(instruction.op, Op::ListPushLocal(slot)
                if !list_local_is_exclusive_in(function, all_functions, slot))
                || matches!(instruction.op, Op::ListSetLocal(slot)
                    if counted_list_set_local(function, all_functions, slot))
        });
        // Which array operands are the last use of a temporary: the arena lets go of those when
        // the instruction has run, so an inline read (`array_size`, `array_get`) of one goes
        // through the bridge instead.
        let array_plan = array_reuse_plan(function, all_functions)
            .map_err(|_| "array holders cannot be proved".to_owned())?;
        // Whether a record or map literal marks the lists it takes as held (see below): the
        // caller of such a function puts the marks back.
        let marks_held_lists = counts_local_updates(function, all_functions);
        // An array read out of a temporary list that held it alone is not marked as held.
        let fresh_array_reads = fresh_array_list_reads(function, all_functions);
        let array_counted_at_run_time = array_plan
            .iter()
            .any(|bits| bits & (ARRAY_PLAN_AT_RUN_TIME * 0b111) != 0);
        let release_on_store = if self.owner_sensitive.get(index).copied().unwrap_or(false) {
            array_release_on_store(function, all_functions)
        } else {
            vec![false; function.code.len()]
        };
        let live_locals_at_ip = live_local_slots_at_ip(function);
        // What the interpreter is handed when it takes over: the locals it will read, and those
        // whose lists, maps or sets are compared, so it finds the holders it would have had.
        let captured_locals_at_ip = {
            let compared =
                collections::compared_locals(function, all_functions, &type_states, records);
            let mut captured = live_locals_at_ip.clone();
            if compared.contains(&true) {
                for (ip, slots) in captured.iter_mut().enumerate() {
                    let Some(Some(types)) = type_states.locals_at_ip.get(ip) else {
                        continue;
                    };
                    for (slot, compared) in compared.iter().enumerate() {
                        // One with no single type here may hold what a turn before left in it.
                        let held = match types.get(slot).and_then(Option::as_ref) {
                            Some(ty) => *ty != Type::Unit,
                            None => *compared && type_states.stored.may_hold(slot, ip),
                        };
                        if *compared && held && !slots.contains(&slot) {
                            slots.push(slot);
                        }
                    }
                }
            }
            captured
        };
        let held_types = collections::local_types(function, &type_states);
        let takes_rows = collections::tracks_rows(function, all_functions);
        // The number lists whose holders are told at each update by comparing names.
        let compared_lists = collections::copied_updates(function, all_functions);
        let named_rows =
            collections::named_row_locals(function, all_functions, &held_types, &compared_lists);
        let depths = stack_depths(function).ok_or_else(|| "invalid stack graph".to_owned())?;
        let (leader_indices, block_for_ip) = bytecode_block_layout(function, &depths)
            .ok_or_else(|| "invalid bytecode block graph".to_owned())?;
        let stack_types = &type_states.stack_at_ip;
        let needs_int2_continuation = function.code.iter().enumerate().any(|(ip, instruction)| {
            let Some(stack) = stack_types.get(ip).and_then(Option::as_ref) else {
                return false;
            };
            native_integer_overflow_operation_at(
                &instruction.op,
                stack,
                function,
                ip,
                &leader_indices,
            ) && stack.len() == 2
                && captured_locals_at_ip.get(ip).is_some_and(Vec::is_empty)
        });
        let needs_continuation = function.code.iter().enumerate().any(|(ip, instruction)| {
            let record_requires_direct_call = match &instruction.op {
                Op::MakeMap(_) => true,
                Op::GetField(record_index, _) | Op::MakeRecord(record_index, _) => records
                    .get(*record_index)
                    .is_some_and(|record| !native_record_has_native_layout(record, records)),
                _ => false,
            };
            let direct_operation_requires_capture = match &instruction.op {
                Op::GetField(_, _) | Op::MakeRecord(_, _) => false,
                Op::Add => stack_types
                    .get(ip)
                    .and_then(Option::as_ref)
                    .is_some_and(|stack| {
                        stack.len() >= 2 && stack[stack.len() - 2..] == [Type::Text, Type::Text]
                    }),
                Op::Index => stack_types
                    .get(ip)
                    .and_then(Option::as_ref)
                    .is_some_and(|stack| {
                        matches!(stack.get(stack.len().saturating_sub(2)), Some(Type::Map(_)))
                    }),
                _ => native_direct_operation_index(&instruction.op).is_some(),
            };
            let tagged_value_requires_capture =
                matches!(
                    &instruction.op,
                    Op::Unwrap
                        | Op::TryResult
                        | Op::GetError
                        | Op::MakeOk
                        | Op::MakeErr
                        | Op::MakeSome
                        | Op::MakeNone
                ) || matches!(&instruction.op, Op::CallFn(_) | Op::MakeClosure(_, _))
                    || native_host_op_code(&instruction.op).is_some()
                    || matches!(&instruction.op, Op::WriteTextAtomic)
                    || matches!(
                        &instruction.op,
                        Op::List(guion_model::ListFunction::Argsort)
                    );
            direct_operation_requires_capture
                || tagged_value_requires_capture
                || record_requires_direct_call
                || stack_types
                    .get(ip)
                    .and_then(Option::as_ref)
                    .is_some_and(|stack| {
                        native_integer_overflow_operation_at(
                            &instruction.op,
                            stack,
                            function,
                            ip,
                            &leader_indices,
                        )
                    })
        });
        let target_config = self.module.target_config();
        let ptr = target_config.pointer_type();
        let mut signature = Signature::new(target_config.default_call_conv);
        signature.params.push(AbiParam::new(ptr)); // argument array
        signature.params.push(AbiParam::new(ptr)); // output array
        signature.params.push(AbiParam::new(ptr)); // shared instruction budget
        signature.params.push(AbiParam::new(types::I64)); // current call depth
        signature.params.push(AbiParam::new(types::I64)); // call depth limit
        signature.params.push(AbiParam::new(ptr)); // shared trace buffer
        signature.params.push(AbiParam::new(ptr)); // invocation-local list arena
        signature.returns.push(AbiParam::new(types::I32));
        let function_id = if direct_entry {
            direct_ids[index]
        } else {
            function_ids[index]
        }
        .ok_or_else(|| "function is not native".to_owned())?;

        let mut context = Context::new();
        context.func = cranelift_codegen::ir::Function::with_name_signature(
            UserFuncName::user(0, function_id.as_u32()),
            signature,
        );

        let reserve_fuel = self
            .module
            .declare_func_in_func(self.reserve_fuel, &mut context.func);
        let release_fuel = self
            .module
            .declare_func_in_func(self.release_fuel, &mut context.func);
        let poll_cancellation = self
            .module
            .declare_func_in_func(self.poll_cancellation, &mut context.func);
        let make_list = self
            .module
            .declare_func_in_func(self.make_list, &mut context.func);
        let list_set_functions = NativeListSetFunctions {
            float_copy: self
                .module
                .declare_func_in_func(self.list_set_float_copy, &mut context.func),
            int_copy: self
                .module
                .declare_func_in_func(self.list_set_int_copy, &mut context.func),
            bool_copy: self
                .module
                .declare_func_in_func(self.list_set_bool_copy, &mut context.func),
            float_local: self
                .module
                .declare_func_in_func(self.list_set_float_local, &mut context.func),
            int_local: self
                .module
                .declare_func_in_func(self.list_set_int_local, &mut context.func),
            bool_local: self
                .module
                .declare_func_in_func(self.list_set_bool_local, &mut context.func),
        };
        let list_push = self
            .module
            .declare_func_in_func(self.list_push, &mut context.func);
        let list_push_value = self
            .module
            .declare_func_in_func(self.list_push_value, &mut context.func);
        let list_push_local_counted = self
            .module
            .declare_func_in_func(self.list_push_local_counted, &mut context.func);
        let mut collection_helper = {
            let mut declared = [None; COLLECTION_HELPERS.len()];
            let ids = self.collection_helpers.clone();
            move |module: &mut JITModule,
                  function: &mut cranelift_codegen::ir::Function,
                  at: usize| {
                *declared[at].get_or_insert_with(|| module.declare_func_in_func(ids[at], function))
            }
        };
        let list_set_value = self
            .module
            .declare_func_in_func(self.list_set_value, &mut context.func);
        let array_f64_target = self
            .module
            .declare_func_in_func(self.array_f64_target, &mut context.func);
        let array_f64_raise = self
            .module
            .declare_func_in_func(self.array_f64_raise, &mut context.func);
        let array_release = self
            .module
            .declare_func_in_func(self.array_release, &mut context.func);
        let array_sum_f64 = self
            .module
            .declare_func_in_func(self.array_sum_f64, &mut context.func);
        let list_argsort = self
            .module
            .declare_func_in_func(self.list_argsort, &mut context.func);
        let charge_copy = self
            .module
            .declare_func_in_func(self.charge_copy, &mut context.func);
        let charge_record = self
            .module
            .declare_func_in_func(self.charge_record, &mut context.func);
        let charge_value_clone = self
            .module
            .declare_func_in_func(self.charge_value_clone, &mut context.func);
        let make_tagged_value = self
            .module
            .declare_func_in_func(self.make_tagged_value, &mut context.func);
        let math_helper = self
            .module
            .declare_func_in_func(self.math, &mut context.func);
        let print = self
            .module
            .declare_func_in_func(self.print, &mut context.func);
        let direct_operations = self
            .direct_operations
            .iter()
            .map(|function_id| {
                self.module
                    .declare_func_in_func(*function_id, &mut context.func)
            })
            .collect::<Vec<_>>();
        let make_record = self
            .module
            .declare_func_in_func(self.make_record, &mut context.func);
        let capture_vm_continuation = self
            .module
            .declare_func_in_func(self.capture_vm_continuation, &mut context.func);
        let capture_vm_continuation_fixed = self
            .module
            .declare_func_in_func(self.capture_vm_continuation_fixed, &mut context.func);
        let capture_vm_continuation_int2 = self
            .module
            .declare_func_in_func(self.capture_vm_continuation_int2, &mut context.func);
        let loop_safepoint = self
            .module
            .declare_func_in_func(self.loop_safepoint, &mut context.func);
        let frame_mark = self
            .module
            .declare_func_in_func(self.frame_mark, &mut context.func);
        let flush_tick = self
            .module
            .declare_func_in_func(self.flush_tick, &mut context.func);
        let higher_order = self
            .module
            .declare_func_in_func(self.higher_order, &mut context.func);
        let make_function = self
            .module
            .declare_func_in_func(self.make_function, &mut context.func);
        let resolve_function = self
            .module
            .declare_func_in_func(self.resolve_function, &mut context.func);
        let count_guest_branch = count_guest_branch.map(|function_id| {
            self.module
                .declare_func_in_func(function_id, &mut context.func)
        });
        let native_function_refs: Vec<_> = function_ids
            .iter()
            .map(|function_id| {
                function_id.map(|function_id| {
                    self.module
                        .declare_func_in_func(function_id, &mut context.func)
                })
            })
            .collect();
        let direct_function_refs: Vec<_> = direct_ids
            .iter()
            .map(|function_id| {
                function_id.map(|function_id| {
                    self.module
                        .declare_func_in_func(function_id, &mut context.func)
                })
            })
            .collect();
        let mut builder_context = FunctionBuilderContext::new();
        let exits = {
            let mut builder = FunctionBuilder::new(&mut context.func, &mut builder_context);
            let entry = builder.create_block();
            builder.append_block_params_for_function_params(entry);
            let params = builder.block_params(entry).to_vec();
            let args_pointer = params[0];
            let result_pointer = params[1];
            let budget_pointer = params[2];
            let depth_value = params[3];
            let depth_limit = params[4];
            let trace_pointer = params[5];
            let arena_pointer = params[6];

            let blocks: Vec<_> = leader_indices
                .iter()
                .filter(|leader| leader.is_some())
                .map(|_| builder.create_block())
                .collect();
            let mut stack_params = vec![Vec::new(); blocks.len()];
            for (ip, block_index) in leader_indices.iter().enumerate() {
                let Some(block_index) = block_index else {
                    continue;
                };
                let mut values = Vec::new();
                for _ in 0..depths[ip].unwrap_or(0) {
                    values.push(builder.append_block_param(blocks[*block_index], types::I64));
                }
                stack_params[*block_index] = values;
            }
            let mut block_instruction_counts = vec![0usize; blocks.len()];
            let mut block_instruction_offsets = vec![0usize; function.code.len()];
            for (ip, block_index) in block_for_ip.iter().enumerate() {
                if depths[ip].is_some() {
                    block_instruction_offsets[ip] = block_instruction_counts[*block_index];
                    block_instruction_counts[*block_index] += 1;
                }
            }
            let fuel_reservation_requirements = fuel_reservation_requirements(
                function,
                &leader_indices,
                &block_for_ip,
                &block_instruction_counts,
            )
            .ok_or_else(|| "invalid fuel reservation graph".to_owned())?;
            let fallback = builder.create_block();
            let divide_zero = builder.create_block();
            let float_nonfinite = builder.create_block();
            let math_domain = builder.create_block();
            let cancelled = builder.create_block();
            let continuation_exit_state = needs_continuation.then(|| {
                let block = builder.create_block();
                let fault_ip = builder.append_block_param(block, types::I64);
                let completed = builder.append_block_param(block, types::I64);
                (block, [fault_ip, completed])
            });
            let continuation_exit = continuation_exit_state
                .map(|(block, _)| block)
                .unwrap_or(fallback);
            let int2_continuation_state = needs_int2_continuation.then(|| {
                let block = builder.create_block();
                let fault_ip = builder.append_block_param(block, types::I64);
                let completed = builder.append_block_param(block, types::I64);
                let first = builder.append_block_param(block, types::I64);
                let second = builder.append_block_param(block, types::I64);
                (block, [fault_ip, completed, first, second])
            });
            let int2_continuation_exit = int2_continuation_state
                .map(|(block, _)| block)
                .unwrap_or(fallback);
            let mut exit_params = Vec::new();
            for block in [
                fallback,
                divide_zero,
                float_nonfinite,
                math_domain,
                cancelled,
            ] {
                let steps = builder.append_block_param(block, types::I64);
                let source_ip = builder.append_block_param(block, types::I64);
                let completed_instructions = builder.append_block_param(block, types::I64);
                exit_params.push([steps, source_ip, completed_instructions]);
            }

            builder.switch_to_block(entry);
            let output_pointer = builder.ins().iadd_imm_s(
                result_pointer,
                (max_result_words.saturating_sub(1) * 8) as i64,
            );
            let trace_length_offset = builder.ins().ishl_imm_s(depth_limit, 4);
            let trace_length_pointer = builder.ins().iadd(trace_pointer, trace_length_offset);
            let steps_var = builder.declare_var(types::I64);
            let fuel_var = builder.declare_var(types::I64);
            let native_calls_var = builder.declare_var(types::I64);
            let mut record_local_storage =
                std::collections::HashMap::<(usize, String), StackSlot>::new();
            let local_vars: Vec<Variable> = (0..function.local_count)
                .map(|_| builder.declare_var(types::I64))
                .collect();
            // Where the row a local names was in the list it was read out of.
            let row_places: Vec<Option<Variable>> = named_rows
                .iter()
                .map(|named| named.then(|| builder.declare_var(types::I64)))
                .collect();
            let mut last_read = None;
            // The map and key of a list one item is read of (`reads_one_item`).
            let mut map_item_from: Option<(
                cranelift_codegen::ir::Value,
                cranelift_codegen::ir::Value,
            )> = None;
            let continuation_codegen = NativeContinuationCodegen {
                pointer_type: ptr,
                capture: capture_vm_continuation,
                capture_fixed: capture_vm_continuation_fixed,
                capture_int2: capture_vm_continuation_int2,
                arena: arena_pointer,
                function_index: index,
                depth: depth_value,
                local_vars: &local_vars,
                live_locals_at_ip: &captured_locals_at_ip,
                steps_var,
                fallback,
                continuation_exit,
                int2_continuation_exit,
                use_int2_continuation_exit: needs_int2_continuation,
            };
            // The local values must be declared once; seed the SSA variables above.
            for (local, variable) in local_vars.iter().enumerate() {
                let zero = builder.ins().iconst(types::I64, 0);
                builder.def_var(*variable, zero);
                if local < function.parameters.len() {
                    let address = builder.ins().iadd_imm_s(args_pointer, (local * 8) as i64);
                    let value = builder
                        .ins()
                        .load(types::I64, MemFlagsData::new(), address, 0);
                    builder.def_var(*variable, value);
                }
            }
            let zero_steps = builder.ins().iconst(types::I64, 0);
            builder.def_var(steps_var, zero_steps);
            for place in row_places.iter().flatten() {
                builder.def_var(*place, zero_steps);
            }
            let handed_fuel =
                builder
                    .ins()
                    .load(types::I64, MemFlagsData::new(), output_pointer, 5 * 8);
            builder.def_var(fuel_var, handed_fuel);
            let first_native_call = builder.ins().iconst(types::I64, 1);
            builder.def_var(native_calls_var, first_native_call);
            // A function that something calls notes where the arena stands before it makes
            // anything, so its safepoints can tell what is its own from what its callers hold.
            let frame_mark_address = if self.frame_mark_functions[index] {
                let slot = builder.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    crate::native_arena::ARENA_MARK_BYTES,
                    3,
                ));
                let address = builder.ins().stack_addr(ptr, slot, 0);
                builder.ins().call(frame_mark, &[arena_pointer, address]);
                address
            } else {
                builder.ins().iconst(ptr, 0)
            };
            builder.ins().jump(blocks[block_for_ip[0]], &[]);

            let mut stack = Vec::new();
            for (ip, instruction) in function.code.iter().enumerate() {
                if let Some(leader_index) = leader_indices[ip] {
                    builder.switch_to_block(blocks[leader_index]);
                    stack = stack_params[leader_index].clone();
                }
                if depths[ip].is_none() {
                    let fault_ip = builder.ins().iconst(types::I64, ip as i64);
                    let calls = builder.use_var(native_calls_var);
                    emit_exit(
                        &mut builder,
                        output_pointer,
                        1,
                        zero_steps,
                        fault_ip,
                        index,
                        calls,
                    );
                    continue;
                }
                let polls_cancellation = ip == 0
                    || matches!(
                        &instruction.op,
                        Op::Jump(target) | Op::JumpIfFalse(target) if *target <= ip
                    );
                if polls_cancellation {
                    let exit_args =
                        step_exit_args(&mut builder, steps_var, ip, block_instruction_offsets[ip]);
                    let cancellation = builder.ins().call(poll_cancellation, &[budget_pointer]);
                    let cancellation = builder.inst_results(cancellation)[0];
                    let no_cancel = builder.ins().iconst(types::I32, 0);
                    let is_cancelled = builder.ins().icmp(IntCC::NotEqual, cancellation, no_cancel);
                    let check_fuel = builder.create_block();
                    builder
                        .ins()
                        .brif(is_cancelled, cancelled, &exit_args, check_fuel, &[]);
                    builder.switch_to_block(check_fuel);
                    builder.seal_block(check_fuel);
                }
                // A backedge in a function that prints: lines held back for batching are written
                // out once they are old enough, so a long loop cannot sit on a line.
                if self.flush_tick_functions[index]
                    && matches!(
                        &instruction.op,
                        Op::Jump(target) | Op::JumpIfFalse(target) if *target <= ip
                    )
                {
                    let ticked = builder.ins().call(flush_tick, &[arena_pointer]);
                    let ticked = builder.inst_results(ticked)[0];
                    let zero = builder.ins().iconst(types::I32, 0);
                    let succeeded = builder.ins().icmp(IntCC::NotEqual, ticked, zero);
                    let exit_args =
                        step_exit_args(&mut builder, steps_var, ip, block_instruction_offsets[ip]);
                    let go_on = builder.create_block();
                    builder
                        .ins()
                        .brif(succeeded, go_on, &[], fallback, &exit_args);
                    builder.switch_to_block(go_on);
                    builder.seal_block(go_on);
                }
                if let Some(required) = leader_indices[ip]
                    .map(|block_index| fuel_reservation_requirements[block_index])
                    .filter(|required| *required > 0)
                {
                    let exit_args =
                        step_exit_args(&mut builder, steps_var, ip, block_instruction_offsets[ip]);
                    let remaining_fuel = builder.use_var(fuel_var);
                    let required_fuel = builder.ins().iconst(types::I64, required as i64);
                    let enough_fuel = builder.ins().icmp(
                        IntCC::SignedGreaterThanOrEqual,
                        remaining_fuel,
                        required_fuel,
                    );
                    let execute = builder.create_block();
                    let refill = builder.create_block();
                    builder.ins().brif(enough_fuel, execute, &[], refill, &[]);
                    builder.switch_to_block(refill);
                    builder
                        .ins()
                        .call(release_fuel, &[budget_pointer, remaining_fuel]);
                    let zero_fuel = builder.ins().iconst(types::I64, 0);
                    builder.def_var(fuel_var, zero_fuel);
                    let chunk = builder.ins().iconst(types::I64, 256.max(required) as i64);
                    let reserve_call = builder.ins().call(reserve_fuel, &[budget_pointer, chunk]);
                    let granted = builder.inst_results(reserve_call)[0];
                    builder.def_var(fuel_var, granted);
                    let has_grant =
                        builder
                            .ins()
                            .icmp(IntCC::SignedGreaterThanOrEqual, granted, required_fuel);
                    let refilled = builder.create_block();
                    builder
                        .ins()
                        .brif(has_grant, refilled, &[], fallback, &exit_args);
                    builder.switch_to_block(refilled);
                    builder.ins().jump(execute, &[]);
                    builder.switch_to_block(execute);
                    builder.seal_block(execute);
                }
                // A record or map literal holds the lists put in it: in a function that decides
                // at run time whether to update a list in place, each is marked as held, and
                // the next update copies it, as the interpreter's does.
                if marks_held_lists {
                    let taken = match instruction.op {
                        Op::MakeRecord(_, count) => count,
                        Op::MakeMap(count) => count.saturating_mul(2),
                        _ => 0,
                    };
                    if let Some(types) = stack_types[ip].as_ref().filter(|_| taken > 0) {
                        let first = stack.len().saturating_sub(taken);
                        for (value, ty) in stack.iter().zip(types.iter()).skip(first) {
                            if matches!(ty, Type::List(item) if counted_list_item(item)) {
                                let cleared = builder.ins().iconst(types::I8, 0);
                                builder.ins().store(
                                    MemFlagsData::new(),
                                    cleared,
                                    *value,
                                    NATIVE_LIST_OWNED_OFFSET,
                                );
                            }
                        }
                    }
                }
                let instruction_stack = stack.clone();
                match &instruction.op {
                    Op::Const(Value::Int(value)) => {
                        let Some(value) = value.to_i64() else {
                            let fault_ip = builder.ins().iconst(types::I64, ip as i64);
                            let unused_fuel = fuel_count_after(
                                &mut builder,
                                fuel_var,
                                block_instruction_offsets[ip] + 1,
                            );
                            store_output(&mut builder, output_pointer, 5, unused_fuel);
                            let steps = step_count_after(
                                &mut builder,
                                steps_var,
                                block_instruction_offsets[ip] + 1,
                            );
                            let calls = builder.use_var(native_calls_var);
                            emit_exit(
                                &mut builder,
                                output_pointer,
                                1,
                                steps,
                                fault_ip,
                                index,
                                calls,
                            );
                            continue;
                        };
                        stack.push(builder.ins().iconst(types::I64, value));
                    }
                    // The word of a constant is known here: a use of one makes nothing.
                    Op::Const(Value::Text(_) | Value::Bytes(_)) | Op::Constant(_) => {
                        let clone_bytes = match &instruction.op {
                            Op::Constant(constant) => {
                                guion_vm_core::cloned_value_allocation(&constant.value)
                            }
                            Op::Const(value) => guion_vm_core::cloned_value_allocation(value),
                            _ => 0,
                        };
                        let handle = self
                            .constant_handles
                            .get(index)
                            .and_then(|handles| handles.get(ip))
                            .copied()
                            .flatten()
                            .ok_or_else(|| "native constant handle is missing".to_owned())?;
                        let handle_value = builder.ins().iconst(types::I64, handle);
                        // A text or byte constant clones its shared storage and charges nothing.
                        if clone_bytes > 0 {
                            let bytes = builder
                                .ins()
                                .iconst(types::I64, i64::try_from(clone_bytes).unwrap_or(i64::MAX));
                            let charged = builder.ins().call(charge_copy, &[arena_pointer, bytes]);
                            let charged = builder.inst_results(charged)[0];
                            let zero = builder.ins().iconst(types::I32, 0);
                            let succeeded = builder.ins().icmp(IntCC::NotEqual, charged, zero);
                            let success = builder.create_block();
                            let exit_args = step_exit_args(
                                &mut builder,
                                steps_var,
                                ip,
                                block_instruction_offsets[ip] + 1,
                            );
                            builder
                                .ins()
                                .brif(succeeded, success, &[], fallback, &exit_args);
                            builder.switch_to_block(success);
                            builder.seal_block(success);
                        }
                        stack.push(handle_value);
                    }
                    Op::Const(Value::Bool(value)) => {
                        stack.push(builder.ins().iconst(types::I64, i64::from(*value)));
                    }
                    Op::Const(Value::Unit) => {
                        stack.push(builder.ins().iconst(types::I64, 0));
                    }
                    Op::Const(Value::Float64(value)) => {
                        stack.push(
                            builder
                                .ins()
                                .iconst(types::I64, value.get().to_bits() as i64),
                        );
                    }
                    Op::MakeList(count) => {
                        let type_stack = stack_types[ip]
                            .as_ref()
                            .ok_or_else(|| "missing list element types".to_owned())?;
                        let first = type_stack
                            .len()
                            .checked_sub(*count)
                            .and_then(|start| type_stack.get(start))
                            .ok_or_else(|| "unsupported empty untyped list".to_owned())?;
                        let item_kind = native_list_kind(first)
                            .ok_or_else(|| "unsupported native list item type".to_owned())?;
                        let mut values = Vec::with_capacity(*count);
                        for _ in 0..*count {
                            values.push(stack.pop().ok_or_else(|| "stack underflow".to_owned())?);
                        }
                        values.reverse();
                        let slot = builder.create_sized_stack_slot(StackSlotData::new(
                            StackSlotKind::ExplicitSlot,
                            ((*count).max(1).saturating_mul(8)) as u32,
                            3,
                        ));
                        let items_pointer = builder.ins().stack_addr(ptr, slot, 0);
                        for (item, value) in values.iter().enumerate() {
                            builder.ins().store(
                                MemFlagsData::new(),
                                *value,
                                items_pointer,
                                (item * 8) as i32,
                            );
                        }
                        let count_value = builder.ins().iconst(
                            types::I64,
                            i64::try_from(*count).map_err(|_| "list is too long".to_owned())?,
                        );
                        let kind_value = builder.ins().iconst(types::I64, item_kind);
                        // Items that are records of scalars are copied into the arena, so the
                        // list holds handles and not the addresses of this frame's words.
                        let not_typed_empty = builder.ins().iconst(
                            types::I64,
                            match layout_record_index(first, records) {
                                Some(record_index) => i64::try_from(record_index)
                                    .map_err(|_| "record index overflow".to_owned())?
                                    .saturating_add(2),
                                None => 0,
                            },
                        );
                        let result = builder.ins().call(
                            make_list,
                            &[
                                arena_pointer,
                                items_pointer,
                                count_value,
                                kind_value,
                                not_typed_empty,
                            ],
                        );
                        let list = builder.inst_results(result)[0];
                        let null = builder.ins().iconst(ptr, 0);
                        let succeeded = builder.ins().icmp(IntCC::NotEqual, list, null);
                        let success = builder.create_block();
                        let exit_args = step_exit_args(
                            &mut builder,
                            steps_var,
                            ip,
                            block_instruction_offsets[ip] + 1,
                        );
                        builder
                            .ins()
                            .brif(succeeded, success, &[], fallback, &exit_args);
                        builder.switch_to_block(success);
                        if collections::is_row_or_rows(first) {
                            // Each row is held by the list from now on.
                            let enter = collection_helper(
                                &mut self.module,
                                builder.func,
                                emit_rows::ROWS_ENTER,
                            );
                            builder.ins().call(enter, &[arena_pointer, list]);
                        }
                        stack.push(list);
                        builder.seal_block(success);
                    }
                    Op::MakeTypedList(item_type) => {
                        let item_kind = native_list_kind(item_type)
                            .ok_or_else(|| "unsupported native typed-list item".to_owned())?;
                        let count = builder.ins().iconst(types::I64, 0);
                        let kind = builder.ins().iconst(types::I64, item_kind);
                        let typed_empty = builder.ins().iconst(types::I64, 1);
                        let no_items = builder.ins().iconst(ptr, 0);
                        let result = builder.ins().call(
                            make_list,
                            &[arena_pointer, no_items, count, kind, typed_empty],
                        );
                        let list = builder.inst_results(result)[0];
                        let null = builder.ins().iconst(ptr, 0);
                        let succeeded = builder.ins().icmp(IntCC::NotEqual, list, null);
                        let success = builder.create_block();
                        let exit_args = step_exit_args(
                            &mut builder,
                            steps_var,
                            ip,
                            block_instruction_offsets[ip] + 1,
                        );
                        builder
                            .ins()
                            .brif(succeeded, success, &[], fallback, &exit_args);
                        builder.switch_to_block(success);
                        stack.push(list);
                        builder.seal_block(success);
                    }
                    Op::Load(slot) => {
                        let value = builder.use_var(local_vars[*slot]);
                        // The interpreter runs a call instruction to `Load 0..n; <host op>;
                        // Return` without cloning the arguments, so the copy of such a function
                        // that direct calls enter charges nothing for these loads.
                        let forwarded = direct_entry && ip < function.parameters.len();
                        let loaded_type = stack_types
                            .get(ip + 1)
                            .and_then(Option::as_ref)
                            .and_then(|types| types.last())
                            .filter(|_| !forwarded);
                        let clone_bytes = loaded_type.map(native_cloned_value_bytes).unwrap_or(0);
                        if loaded_type.is_some_and(native_value_clone_uses_helper) {
                            let exit_args = step_exit_args(
                                &mut builder,
                                steps_var,
                                ip,
                                block_instruction_offsets[ip] + 1,
                            );
                            let charged = builder
                                .ins()
                                .call(charge_value_clone, &[arena_pointer, value]);
                            let charged = builder.inst_results(charged)[0];
                            let zero = builder.ins().iconst(types::I32, 0);
                            let succeeded = builder.ins().icmp(IntCC::NotEqual, charged, zero);
                            let success = builder.create_block();
                            builder
                                .ins()
                                .brif(succeeded, success, &[], fallback, &exit_args);
                            builder.switch_to_block(success);
                            builder.seal_block(success);
                        } else if clone_bytes > 0 {
                            let exit_args = step_exit_args(
                                &mut builder,
                                steps_var,
                                ip,
                                block_instruction_offsets[ip] + 1,
                            );
                            let bytes = builder
                                .ins()
                                .iconst(types::I64, i64::try_from(clone_bytes).unwrap_or(i64::MAX));
                            let charged = builder.ins().call(charge_copy, &[arena_pointer, bytes]);
                            let charged = builder.inst_results(charged)[0];
                            let zero = builder.ins().iconst(types::I32, 0);
                            let succeeded = builder.ins().icmp(IntCC::NotEqual, charged, zero);
                            let success = builder.create_block();
                            builder
                                .ins()
                                .brif(succeeded, success, &[], fallback, &exit_args);
                            builder.switch_to_block(success);
                            builder.seal_block(success);
                        }
                        stack.push(value);
                    }
                    // An item of a list in a map, its length, or a field of a record in one, where
                    // the map holds it.
                    Op::Index | Op::Length | Op::GetField(_, _) if map_item_from.is_some() => {
                        let place = map_item_from
                            .take()
                            .ok_or_else(|| "missing map lookup".to_owned())?;
                        let (read, item) = match instruction.op {
                            Op::Index => (
                                crate::MAP_READ_ITEM,
                                stack.pop().ok_or_else(|| "stack underflow".to_owned())?,
                            ),
                            Op::GetField(_, field) => (
                                crate::MAP_READ_FIELD,
                                builder.ins().iconst(types::I64, field as i64),
                            ),
                            _ => (crate::MAP_READ_LENGTH, builder.ins().iconst(types::I64, 0)),
                        };
                        // What stood for the value.
                        stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        let helper =
                            collection_helper(&mut self.module, builder.func, emit_rows::MAP_ITEM);
                        let (word, known) = emit_rows::emit_map_item(
                            &mut builder,
                            helper,
                            arena_pointer,
                            place,
                            read,
                            item,
                        );
                        emit_or_fallback(
                            &mut builder,
                            known,
                            steps_var,
                            ip,
                            block_instruction_offsets[ip] + 1,
                            fallback,
                        );
                        stack.push(word);
                    }
                    Op::GetField(record_index, field_index) => {
                        let definition = records
                            .get(*record_index)
                            .ok_or_else(|| "record definition is missing".to_owned())?;
                        if native_record_has_native_layout(definition, records) {
                            let record = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                            let fields = builder.ins().load(
                                ptr,
                                MemFlagsData::new(),
                                record,
                                std::mem::offset_of!(NativeRecord, fields) as i32,
                            );
                            let offset =
                                native_record_field_offset(definition, *field_index, records)
                                    .ok_or_else(|| "native record field is missing".to_owned())?;
                            let field_address = builder
                                .ins()
                                .iadd_imm_s(fields, offset.saturating_mul(8) as i64);
                            let field_type =
                                definition.fields.get(*field_index).map(|field| &field.ty);
                            let inline_words = field_type
                                .and_then(|ty| native_inline_record(ty, records))
                                .and_then(|nested| native_record_words(nested, records));
                            let value = if let Some(words) = inline_words {
                                // An inline record is read in place: its descriptor points into
                                // the outer record's words. Anything that keeps it copies them.
                                emit_native_record_descriptor(
                                    &mut builder,
                                    ptr,
                                    field_address,
                                    words,
                                )
                            } else {
                                builder.ins().load(
                                    types::I64,
                                    MemFlagsData::new(),
                                    field_address,
                                    0,
                                )
                            };
                            let clone_bytes =
                                field_type.map(native_cloned_value_bytes).unwrap_or(0);
                            if clone_bytes > 0 {
                                let exit_args = step_exit_args(
                                    &mut builder,
                                    steps_var,
                                    ip,
                                    block_instruction_offsets[ip] + 1,
                                );
                                let bytes = builder.ins().iconst(
                                    types::I64,
                                    i64::try_from(clone_bytes).unwrap_or(i64::MAX),
                                );
                                let charged =
                                    builder.ins().call(charge_copy, &[arena_pointer, bytes]);
                                let charged = builder.inst_results(charged)[0];
                                let zero = builder.ins().iconst(types::I32, 0);
                                let succeeded = builder.ins().icmp(IntCC::NotEqual, charged, zero);
                                let success = builder.create_block();
                                builder
                                    .ins()
                                    .brif(succeeded, success, &[], fallback, &exit_args);
                                builder.switch_to_block(success);
                                builder.seal_block(success);
                            }
                            stack.push(value);
                        } else {
                            let input_types = stack_types[ip]
                                .as_ref()
                                .ok_or_else(|| "missing native bridge input types".to_owned())?;
                            let argument_start = input_types
                                .len()
                                .checked_sub(1)
                                .ok_or_else(|| "native bridge stack underflow".to_owned())?;
                            let arguments = stack.split_off(argument_start);
                            let result_type = stack_types
                                .get(ip + 1)
                                .and_then(Option::as_ref)
                                .and_then(|types| types.last())
                                .ok_or_else(|| "missing native bridge result type".to_owned())?;
                            let local_tags =
                                continuation_local_tags(function, &type_states, ip, records);
                            let stack_tags = continuation_stack_tags(
                                &type_states,
                                ip,
                                instruction_stack.len(),
                                records,
                            );
                            let value = emit_native_direct_operation_call(
                                &mut builder,
                                ptr,
                                direct_operations[5],
                                continuation_codegen,
                                ip,
                                block_instruction_offsets[ip],
                                &arguments,
                                &input_types[argument_start..],
                                result_type,
                                &local_tags,
                                &instruction_stack,
                                &stack_tags,
                            )?;
                            stack.push(value);
                        }
                    }
                    Op::MakeMap(count) => {
                        let input_types = stack_types[ip]
                            .as_ref()
                            .ok_or_else(|| "missing map literal types".to_owned())?;
                        let argument_start = count
                            .checked_mul(2)
                            .and_then(|words| input_types.len().checked_sub(words))
                            .ok_or_else(|| "native bridge stack underflow".to_owned())?;
                        let arguments = stack.split_off(argument_start);
                        let result_type = stack_types
                            .get(ip + 1)
                            .and_then(Option::as_ref)
                            .and_then(|types| types.last())
                            .ok_or_else(|| "missing map literal type".to_owned())?;
                        let local_tags =
                            continuation_local_tags(function, &type_states, ip, records);
                        let stack_tags = continuation_stack_tags(
                            &type_states,
                            ip,
                            instruction_stack.len(),
                            records,
                        );
                        let value = emit_native_make_record_call(
                            &mut builder,
                            ptr,
                            make_record,
                            continuation_codegen,
                            ip,
                            block_instruction_offsets[ip],
                            &arguments,
                            &input_types[argument_start..],
                            result_type,
                            records,
                            &local_tags,
                            &instruction_stack,
                            &stack_tags,
                        )?;
                        stack.push(value);
                    }
                    Op::MakeRecord(record_index, field_count) => {
                        let definition = records
                            .get(*record_index)
                            .ok_or_else(|| "record definition is missing".to_owned())?;
                        if definition.fields.len() != *field_count {
                            return Err("record field count mismatch".into());
                        }
                        if !native_record_has_native_layout(definition, records) {
                            let input_types = stack_types[ip]
                                .as_ref()
                                .ok_or_else(|| "missing native bridge input types".to_owned())?;
                            let argument_start = input_types
                                .len()
                                .checked_sub(*field_count)
                                .ok_or_else(|| "native bridge stack underflow".to_owned())?;
                            let arguments = stack.split_off(argument_start);
                            let result_type = stack_types
                                .get(ip + 1)
                                .and_then(Option::as_ref)
                                .and_then(|types| types.last())
                                .ok_or_else(|| "missing native bridge result type".to_owned())?;
                            let local_tags =
                                continuation_local_tags(function, &type_states, ip, records);
                            let stack_tags = continuation_stack_tags(
                                &type_states,
                                ip,
                                instruction_stack.len(),
                                records,
                            );
                            let value = emit_native_make_record_call(
                                &mut builder,
                                ptr,
                                make_record,
                                continuation_codegen,
                                ip,
                                block_instruction_offsets[ip],
                                &arguments,
                                &input_types[argument_start..],
                                result_type,
                                records,
                                &local_tags,
                                &instruction_stack,
                                &stack_tags,
                            )?;
                            stack.push(value);
                        } else {
                            let charge_bytes = std::mem::size_of::<Vec<Value>>()
                                .saturating_add(
                                    field_count.saturating_mul(std::mem::size_of::<Value>()),
                                )
                                .saturating_add(definition.name.len());
                            let charge_bytes = builder.ins().iconst(
                                types::I64,
                                i64::try_from(charge_bytes).unwrap_or(i64::MAX),
                            );
                            let charged = builder
                                .ins()
                                .call(charge_record, &[arena_pointer, charge_bytes]);
                            let charged = builder.inst_results(charged)[0];
                            let zero = builder.ins().iconst(types::I32, 0);
                            let succeeded = builder.ins().icmp(IntCC::NotEqual, charged, zero);
                            let success = builder.create_block();
                            let exit_args = step_exit_args(
                                &mut builder,
                                steps_var,
                                ip,
                                block_instruction_offsets[ip] + 1,
                            );
                            builder
                                .ins()
                                .brif(succeeded, success, &[], fallback, &exit_args);
                            builder.switch_to_block(success);
                            let mut fields = Vec::with_capacity(*field_count);
                            for _ in 0..*field_count {
                                fields
                                    .push(stack.pop().ok_or_else(|| "stack underflow".to_owned())?);
                            }
                            fields.reverse();
                            let words = native_record_words(definition, records)
                                .ok_or_else(|| "native record layout is missing".to_owned())?;
                            let fields_slot = builder.create_sized_stack_slot(StackSlotData::new(
                                StackSlotKind::ExplicitSlot,
                                (words.max(1).saturating_mul(8)) as u32,
                                3,
                            ));
                            let fields_pointer = builder.ins().stack_addr(ptr, fields_slot, 0);
                            let mut offset = 0;
                            for (value, field) in fields.iter().zip(&definition.fields) {
                                if let Some(nested) = native_inline_record(&field.ty, records) {
                                    let nested_words = native_record_words(nested, records)
                                        .ok_or_else(|| {
                                            "native record layout is missing".to_owned()
                                        })?;
                                    let destination = builder
                                        .ins()
                                        .iadd_imm_s(fields_pointer, (offset * 8) as i64);
                                    emit_native_record_copy(
                                        &mut builder,
                                        ptr,
                                        *value,
                                        destination,
                                        nested_words,
                                    );
                                    offset += nested_words;
                                } else {
                                    builder.ins().store(
                                        MemFlagsData::new(),
                                        *value,
                                        fields_pointer,
                                        (offset * 8) as i32,
                                    );
                                    offset += 1;
                                }
                            }
                            let descriptor = emit_native_record_descriptor(
                                &mut builder,
                                ptr,
                                fields_pointer,
                                words,
                            );
                            stack.push(descriptor);
                        }
                    }
                    Op::Length
                        if stack_types[ip]
                            .as_ref()
                            .and_then(|types| types.last())
                            .is_some_and(|ty| {
                                matches!(ty, Type::Text | Type::Map(_) | Type::Bytes)
                            }) =>
                    {
                        let text = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        let input_types = stack_types[ip]
                            .as_ref()
                            .ok_or_else(|| "missing text length input type".to_owned())?;
                        let local_tags =
                            continuation_local_tags(function, &type_states, ip, records);
                        let stack_tags = continuation_stack_tags(
                            &type_states,
                            ip,
                            instruction_stack.len(),
                            records,
                        );
                        let length = emit_native_direct_operation_call(
                            &mut builder,
                            ptr,
                            direct_operations[native_direct_operation_index(&instruction.op)
                                .ok_or_else(|| "missing text length operation".to_owned())?],
                            continuation_codegen,
                            ip,
                            block_instruction_offsets[ip],
                            &[text],
                            &input_types[input_types.len() - 1..],
                            &Type::Int,
                            &local_tags,
                            &instruction_stack,
                            &stack_tags,
                        )?;
                        stack.push(length);
                    }
                    Op::Length => {
                        let handle = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        let list = handle;
                        let length = builder.ins().load(
                            types::I64,
                            MemFlagsData::new(),
                            list,
                            std::mem::offset_of!(NativeFloatList, len) as i32,
                        );
                        stack.push(length);
                    }
                    Op::Index
                        if stack_types
                            .get(ip + 1)
                            .and_then(Option::as_ref)
                            .and_then(|types| types.last())
                            .is_some_and(|read| {
                                reads_one_number(function, &leader_indices, ip, read, records)
                            })
                            && stack_types[ip]
                                .as_ref()
                                .and_then(|types| types.get(types.len().saturating_sub(2)))
                                .is_some_and(|ty| matches!(ty, Type::Map(_))) =>
                    {
                        let key = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        let map = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        map_item_from = Some((map, key));
                        stack.push(builder.ins().iconst(types::I64, 0));
                    }
                    Op::Index => {
                        let map_lookup = stack_types[ip]
                            .as_ref()
                            .and_then(|types| types.get(types.len().saturating_sub(2)))
                            .is_some_and(|ty| matches!(ty, Type::Map(_)));
                        if map_lookup {
                            let key = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                            let map = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                            let input_types = stack_types[ip]
                                .as_ref()
                                .ok_or_else(|| "missing map index input types".to_owned())?;
                            let argument_start = input_types
                                .len()
                                .checked_sub(2)
                                .ok_or_else(|| "map index stack underflow".to_owned())?;
                            let result_type = stack_types
                                .get(ip + 1)
                                .and_then(Option::as_ref)
                                .and_then(|types| types.last())
                                .ok_or_else(|| "missing map index result type".to_owned())?;
                            let operation_index = native_direct_operation_index(&instruction.op)
                                .ok_or_else(|| "missing native map index operation".to_owned())?;
                            let local_tags =
                                continuation_local_tags(function, &type_states, ip, records);
                            let stack_tags = continuation_stack_tags(
                                &type_states,
                                ip,
                                instruction_stack.len(),
                                records,
                            );
                            // A list read before is read again from the copy of it machine code
                            // has.
                            let known = matches!(result_type, Type::List(item)
                                if !matches!(**item, Type::Record(_)))
                            .then(|| {
                                let helper = collection_helper(
                                    &mut self.module,
                                    builder.func,
                                    emit_rows::MAP_LIST,
                                );
                                let ty = builder
                                    .ins()
                                    .iconst(types::I64, crate::intern_type(result_type));
                                let call =
                                    builder.ins().call(helper, &[arena_pointer, map, key, ty]);
                                let list = builder.inst_results(call)[0];
                                let done = builder.create_block();
                                builder.append_block_param(done, types::I64);
                                let unknown = builder.create_block();
                                builder.ins().brif(
                                    list,
                                    done,
                                    &[BlockArg::Value(list)],
                                    unknown,
                                    &[],
                                );
                                builder.switch_to_block(unknown);
                                builder.seal_block(unknown);
                                done
                            });
                            let value = emit_native_direct_operation_call(
                                &mut builder,
                                ptr,
                                direct_operations[operation_index],
                                continuation_codegen,
                                ip,
                                block_instruction_offsets[ip],
                                &[map, key],
                                &input_types[argument_start..],
                                result_type,
                                &local_tags,
                                &instruction_stack,
                                &stack_tags,
                            )?;
                            let value = emit_adopted_list(
                                &mut builder,
                                make_tagged_value,
                                arena_pointer,
                                value,
                                result_type,
                                continuation_codegen,
                                ip,
                                block_instruction_offsets[ip],
                                &local_tags,
                                &instruction_stack,
                                &stack_tags,
                            );
                            let value = match known {
                                Some(done) => {
                                    builder.ins().jump(done, &[BlockArg::Value(value)]);
                                    builder.switch_to_block(done);
                                    builder.seal_block(done);
                                    builder.block_params(done)[0]
                                }
                                None => value,
                            };
                            stack.push(value);
                        } else {
                            last_read = stack.last().map(|at| (ip, *at));
                            let indexed_type = stack_types[ip]
                                .as_ref()
                                .and_then(|types| types.get(types.len().saturating_sub(2)))
                                .and_then(|collection_type| match collection_type {
                                    Type::List(item_type) => Some(item_type.as_ref()),
                                    _ => None,
                                });
                            let index = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                            let handle = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                            let list = handle;
                            let length = builder.ins().load(
                                types::I64,
                                MemFlagsData::new(),
                                list,
                                std::mem::offset_of!(NativeFloatList, len) as i32,
                            );
                            // Unsigned comparison also rejects negative signed indices, whose
                            // bit patterns sort above any valid list length.
                            let in_bounds =
                                builder.ins().icmp(IntCC::UnsignedLessThan, index, length);
                            let load_item = builder.create_block();
                            let fault_args = step_exit_args(
                                &mut builder,
                                steps_var,
                                ip,
                                block_instruction_offsets[ip] + 1,
                            );
                            builder
                                .ins()
                                .brif(in_bounds, load_item, &[], fallback, &fault_args);
                            builder.switch_to_block(load_item);
                            let data = builder.ins().load(
                                ptr,
                                MemFlagsData::new(),
                                list,
                                std::mem::offset_of!(NativeFloatList, data) as i32,
                            );
                            let byte_offset = builder.ins().ishl_imm_u(index, 3);
                            let item_address = builder.ins().iadd(data, byte_offset);
                            let value = builder.ins().load(
                                types::I64,
                                MemFlagsData::new(),
                                item_address,
                                0,
                            );
                            if indexed_type.is_some_and(native_value_clone_uses_helper) {
                                let exit_args = step_exit_args(
                                    &mut builder,
                                    steps_var,
                                    ip,
                                    block_instruction_offsets[ip] + 1,
                                );
                                let charged = builder
                                    .ins()
                                    .call(charge_value_clone, &[arena_pointer, value]);
                                let charged = builder.inst_results(charged)[0];
                                let zero = builder.ins().iconst(types::I32, 0);
                                let succeeded = builder.ins().icmp(IntCC::NotEqual, charged, zero);
                                let success = builder.create_block();
                                builder
                                    .ins()
                                    .brif(succeeded, success, &[], fallback, &exit_args);
                                builder.switch_to_block(success);
                                builder.seal_block(success);
                            } else if let Some(clone_bytes) =
                                indexed_type.map(native_cloned_value_bytes)
                            {
                                if clone_bytes > 0 {
                                    let exit_args = step_exit_args(
                                        &mut builder,
                                        steps_var,
                                        ip,
                                        block_instruction_offsets[ip] + 1,
                                    );
                                    let bytes = builder.ins().iconst(
                                        types::I64,
                                        i64::try_from(clone_bytes).unwrap_or(i64::MAX),
                                    );
                                    let charged =
                                        builder.ins().call(charge_copy, &[arena_pointer, bytes]);
                                    let charged = builder.inst_results(charged)[0];
                                    let zero = builder.ins().iconst(types::I32, 0);
                                    let succeeded =
                                        builder.ins().icmp(IntCC::NotEqual, charged, zero);
                                    let success = builder.create_block();
                                    builder.ins().brif(
                                        succeeded,
                                        success,
                                        &[],
                                        fallback,
                                        &exit_args,
                                    );
                                    builder.switch_to_block(success);
                                    builder.seal_block(success);
                                }
                            }
                            stack.push(value);
                            builder.seal_block(load_item);
                        }
                    }
                    Op::Store(slot) => {
                        let Some(value) = stack.pop() else {
                            return Err("stack underflow".into());
                        };
                        if let (Some(place), Some((read, at))) = (row_places[*slot], last_read) {
                            if read + 1 == ip && leader_indices[ip].is_none() {
                                builder.def_var(place, at);
                            }
                        }
                        let array_type = type_states
                            .locals_at_ip
                            .get(ip)
                            .and_then(Option::as_ref)
                            .and_then(|locals| locals.get(*slot))
                            .and_then(Option::as_ref)
                            .filter(|ty| matches!(ty, Type::Array(_)))
                            .cloned();
                        if let Some(array_type) = array_type.filter(|_| release_on_store[ip]) {
                            // The array the local held is let go of as the store replaces it,
                            // as the interpreter frees it, unless another name in the function
                            // holds it (or, for a view not marked owned, a caller might).
                            let old = builder.use_var(local_vars[*slot]);
                            let mut held = builder.ins().icmp(IntCC::Equal, old, value);
                            let locals = type_states
                                .locals_at_ip
                                .get(ip)
                                .and_then(Option::as_ref)
                                .ok_or_else(|| "missing local types".to_owned())?;
                            for (other, ty) in locals.iter().enumerate() {
                                if other != *slot && ty.as_ref() == Some(&array_type) {
                                    let other = builder.use_var(local_vars[other]);
                                    let same = builder.ins().icmp(IntCC::Equal, other, old);
                                    held = builder.ins().bor(held, same);
                                }
                            }
                            let below_types = stack_types[ip]
                                .as_ref()
                                .ok_or_else(|| "missing stack types".to_owned())?;
                            for (below, ty) in stack.iter().zip(below_types.iter()) {
                                if *ty == array_type {
                                    let same = builder.ins().icmp(IntCC::Equal, *below, old);
                                    held = builder.ins().bor(held, same);
                                }
                            }
                            let held = builder.ins().uextend(types::I64, held);
                            builder
                                .ins()
                                .call(array_release, &[arena_pointer, old, held]);
                        }
                        let stored_record = stack_types[ip]
                            .as_ref()
                            .and_then(|types| types.last())
                            .and_then(|ty| inline_record(ty, records))
                            .and_then(|record| {
                                Some((record.name.clone(), native_record_words(record, records)?))
                            });
                        if let Some((name, words)) = stored_record {
                            // A native-layout record lives in memory owned by whatever made it (a
                            // call's output block, a constructor's slot, another local), and that
                            // memory is reused when the code runs again. Each record local
                            // therefore keeps its own copy.
                            let storage = *record_local_storage
                                .entry((*slot, name.to_string()))
                                .or_insert_with(|| {
                                    builder.create_sized_stack_slot(StackSlotData::new(
                                        StackSlotKind::ExplicitSlot,
                                        (words.max(1).saturating_mul(8)) as u32,
                                        3,
                                    ))
                                });
                            let destination = builder.ins().stack_addr(ptr, storage, 0);
                            emit_native_record_copy(&mut builder, ptr, value, destination, words);
                            let descriptor = emit_native_record_descriptor(
                                &mut builder,
                                ptr,
                                destination,
                                words,
                            );
                            builder.def_var(local_vars[*slot], descriptor);
                        } else {
                            builder.def_var(local_vars[*slot], value);
                        }
                    }
                    Op::Pop => {
                        stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                    }
                    Op::Assert => {
                        let condition = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        // A failed assertion replays in the VM, which raises `R_ASSERTION`.
                        let holds = builder.create_block();
                        let exit_args = step_exit_args(
                            &mut builder,
                            steps_var,
                            ip,
                            block_instruction_offsets[ip],
                        );
                        builder
                            .ins()
                            .brif(condition, holds, &[], fallback, &exit_args);
                        builder.switch_to_block(holds);
                        builder.seal_block(holds);
                        stack.push(builder.ins().iconst(types::I64, 0));
                    }
                    Op::AssertValues => {
                        let condition = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        let kept = stack
                            .len()
                            .checked_sub(2)
                            .ok_or_else(|| "stack underflow".to_owned())?;
                        stack.truncate(kept);
                        // As `Assert`: a failure replays in the VM, which raises it.
                        let holds = builder.create_block();
                        let exit_args = step_exit_args(
                            &mut builder,
                            steps_var,
                            ip,
                            block_instruction_offsets[ip],
                        );
                        builder
                            .ins()
                            .brif(condition, holds, &[], fallback, &exit_args);
                        builder.switch_to_block(holds);
                        builder.seal_block(holds);
                    }
                    Op::AssertFail { operands, message } => {
                        let taken = usize::from(*operands) * 2 + usize::from(*message);
                        stack.truncate(
                            stack
                                .len()
                                .checked_sub(taken)
                                .ok_or_else(|| "stack underflow".to_owned())?,
                        );
                        // The failure replays in the VM, which raises it with the values. The
                        // branch that is never taken keeps the code after it reachable.
                        let never = builder.ins().iconst(types::I8, 0);
                        let beyond = builder.create_block();
                        let exit_args = step_exit_args(
                            &mut builder,
                            steps_var,
                            ip,
                            block_instruction_offsets[ip],
                        );
                        builder.ins().brif(never, beyond, &[], fallback, &exit_args);
                        builder.switch_to_block(beyond);
                        builder.seal_block(beyond);
                    }
                    Op::Add | Op::Subtract | Op::Multiply => {
                        let right = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        let left = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        let operand_types = stack_types[ip]
                            .as_ref()
                            .ok_or_else(|| "missing arithmetic operand types".to_owned())?;
                        let text_operands = operand_types.len() >= 2
                            && operand_types[operand_types.len() - 2..] == [Type::Text, Type::Text];
                        if text_operands {
                            let argument_start = operand_types.len() - 2;
                            let local_tags =
                                continuation_local_tags(function, &type_states, ip, records);
                            let stack_tags = continuation_stack_tags(
                                &type_states,
                                ip,
                                instruction_stack.len(),
                                records,
                            );
                            let operation_index = native_direct_operation_index(&instruction.op)
                                .ok_or_else(|| "missing text concatenation operation".to_owned())?;
                            let value = emit_native_direct_operation_call(
                                &mut builder,
                                ptr,
                                direct_operations[operation_index],
                                continuation_codegen,
                                ip,
                                block_instruction_offsets[ip],
                                &[left, right],
                                &operand_types[argument_start..],
                                &Type::Text,
                                &local_tags,
                                &instruction_stack,
                                &stack_tags,
                            )?;
                            stack.push(value);
                        } else if operand_types.last() == Some(&Type::Float64) {
                            let left = builder.ins().bitcast(types::F64, MemFlagsData::new(), left);
                            let right =
                                builder
                                    .ins()
                                    .bitcast(types::F64, MemFlagsData::new(), right);
                            let value = match &instruction.op {
                                Op::Add => builder.ins().fadd(left, right),
                                Op::Subtract => builder.ins().fsub(left, right),
                                Op::Multiply => builder.ins().fmul(left, right),
                                _ => unreachable!(),
                            };
                            emit_float_finite_guard(
                                &mut builder,
                                value,
                                float_nonfinite,
                                steps_var,
                                ip,
                                block_instruction_offsets[ip] + 1,
                            );
                            stack.push(builder.ins().bitcast(
                                types::I64,
                                MemFlagsData::new(),
                                value,
                            ));
                        } else {
                            let (value, overflow) = match &instruction.op {
                                Op::Add => builder.ins().sadd_overflow(left, right),
                                Op::Subtract => builder.ins().ssub_overflow(left, right),
                                Op::Multiply => builder.ins().smul_overflow(left, right),
                                _ => unreachable!(),
                            };
                            let local_tags =
                                continuation_local_tags(function, &type_states, ip, records);
                            let stack_tags = continuation_stack_tags(
                                &type_states,
                                ip,
                                instruction_stack.len(),
                                records,
                            );
                            emit_native_overflow_side_exit(
                                &mut builder,
                                overflow,
                                continuation_codegen,
                                ip,
                                block_instruction_offsets[ip],
                                &local_tags,
                                &instruction_stack,
                                &stack_tags,
                            );
                            stack.push(value);
                        }
                    }
                    Op::Negate => {
                        let value = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        if stack_types[ip].as_ref().and_then(|types| types.last())
                            == Some(&Type::Float64)
                        {
                            let sign_mask = builder.ins().iconst(types::I64, i64::MIN);
                            stack.push(builder.ins().bxor(value, sign_mask));
                        } else {
                            let zero = builder.ins().iconst(types::I64, 0);
                            let may_overflow = stack_types[ip].as_ref().is_some_and(|stack| {
                                native_integer_overflow_operation_at(
                                    &instruction.op,
                                    stack,
                                    function,
                                    ip,
                                    &leader_indices,
                                )
                            });
                            if may_overflow {
                                let (negated, overflow) = builder.ins().ssub_overflow(zero, value);
                                let local_tags =
                                    continuation_local_tags(function, &type_states, ip, records);
                                let stack_tags = continuation_stack_tags(
                                    &type_states,
                                    ip,
                                    instruction_stack.len(),
                                    records,
                                );
                                emit_native_overflow_side_exit(
                                    &mut builder,
                                    overflow,
                                    continuation_codegen,
                                    ip,
                                    block_instruction_offsets[ip],
                                    &local_tags,
                                    &instruction_stack,
                                    &stack_tags,
                                );
                                stack.push(negated);
                            } else {
                                stack.push(builder.ins().isub(zero, value));
                            }
                        }
                    }
                    Op::Not => {
                        let value = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        let zero = builder.ins().iconst(types::I64, 0);
                        let result = builder.ins().icmp(IntCC::Equal, value, zero);
                        stack.push(builder.ins().uextend(types::I64, result));
                    }
                    Op::Equal
                    | Op::NotEqual
                    | Op::Less
                    | Op::LessEqual
                    | Op::Greater
                    | Op::GreaterEqual => {
                        let right = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        let left = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        let operand_types = stack_types[ip]
                            .as_ref()
                            .ok_or_else(|| "missing comparison operand types".to_owned())?;
                        let text_operands = operand_types.len() >= 2
                            && operand_types[operand_types.len() - 2..] == [Type::Text, Type::Text];
                        if text_operands {
                            let argument_start = operand_types.len() - 2;
                            let result_type = Type::Bool;
                            let operation_index = native_direct_operation_index(&instruction.op)
                                .ok_or_else(|| "missing text equality operation".to_owned())?;
                            let local_tags =
                                continuation_local_tags(function, &type_states, ip, records);
                            let stack_tags = continuation_stack_tags(
                                &type_states,
                                ip,
                                instruction_stack.len(),
                                records,
                            );
                            let result = emit_native_direct_operation_call(
                                &mut builder,
                                ptr,
                                direct_operations[operation_index],
                                continuation_codegen,
                                ip,
                                block_instruction_offsets[ip],
                                &[left, right],
                                &operand_types[argument_start..],
                                &result_type,
                                &local_tags,
                                &instruction_stack,
                                &stack_tags,
                            )?;
                            stack.push(result);
                        } else if let Some(list_type @ Type::List(_)) = operand_types.last() {
                            let helper = collection_helper(
                                &mut self.module,
                                builder.func,
                                emit_rows::LISTS_EQUAL,
                            );
                            let ty = builder
                                .ins()
                                .iconst(types::I64, compared_list_code(list_type));
                            let call = builder
                                .ins()
                                .call(helper, &[arena_pointer, left, right, ty]);
                            let answer = builder.inst_results(call)[0];
                            emit_or_fallback(
                                &mut builder,
                                answer,
                                steps_var,
                                ip,
                                block_instruction_offsets[ip] + 1,
                                fallback,
                            );
                            let wanted = if matches!(instruction.op, Op::Equal) {
                                crate::LISTS_ARE_EQUAL
                            } else {
                                crate::LISTS_DIFFER
                            };
                            let result = builder.ins().icmp_imm_s(IntCC::Equal, answer, wanted);
                            stack.push(builder.ins().uextend(types::I64, result));
                        } else if let Some(definition) = operand_types
                            .last()
                            .and_then(|ty| native_inline_record(ty, records))
                            .filter(|_| matches!(instruction.op, Op::Equal | Op::NotEqual))
                        {
                            // Word by word, as the interpreter compares fields: Int and Bool
                            // words as integers, Float64 words as IEEE numbers (so -0.0 equals
                            // 0.0). Both records have this type, so they share a layout.
                            let mut word_types = Vec::new();
                            native_record_word_types(definition, records, &mut word_types);
                            let left_words = builder.ins().load(
                                ptr,
                                MemFlagsData::new(),
                                left,
                                std::mem::offset_of!(NativeRecord, fields) as i32,
                            );
                            let right_words = builder.ins().load(
                                ptr,
                                MemFlagsData::new(),
                                right,
                                std::mem::offset_of!(NativeRecord, fields) as i32,
                            );
                            let mut equal = builder.ins().iconst(types::I8, 1);
                            for (word, word_type) in word_types.iter().enumerate() {
                                let offset = (word * 8) as i32;
                                let a = builder.ins().load(
                                    types::I64,
                                    MemFlagsData::new(),
                                    left_words,
                                    offset,
                                );
                                let b = builder.ins().load(
                                    types::I64,
                                    MemFlagsData::new(),
                                    right_words,
                                    offset,
                                );
                                let same = if *word_type == Type::Float64 {
                                    let a =
                                        builder.ins().bitcast(types::F64, MemFlagsData::new(), a);
                                    let b =
                                        builder.ins().bitcast(types::F64, MemFlagsData::new(), b);
                                    builder.ins().fcmp(FloatCC::Equal, a, b)
                                } else {
                                    builder.ins().icmp(IntCC::Equal, a, b)
                                };
                                equal = builder.ins().band(equal, same);
                            }
                            let result = if matches!(instruction.op, Op::Equal) {
                                equal
                            } else {
                                let one = builder.ins().iconst(types::I8, 1);
                                builder.ins().bxor(equal, one)
                            };
                            stack.push(builder.ins().uextend(types::I64, result));
                        } else if matches!(instruction.op, Op::Equal | Op::NotEqual)
                            && matches!(operand_types.last(), Some(Type::Record(_)))
                        {
                            // A record that is not a block of scalar words: both records go to
                            // the interpreter's own equality, as the values the arena holds.
                            let argument_start = operand_types.len() - 2;
                            let operation_index = native_direct_operation_index(&instruction.op)
                                .ok_or_else(|| "missing record equality operation".to_owned())?;
                            let tag = operand_types.last().and_then(|ty| match ty {
                                Type::Record(name) => records
                                    .iter()
                                    .position(|record| {
                                        record.name == *name
                                            && native_record_has_native_layout(record, records)
                                    })
                                    .and_then(native_record_bridge_tag),
                                _ => None,
                            });
                            let local_tags =
                                continuation_local_tags(function, &type_states, ip, records);
                            let stack_tags = continuation_stack_tags(
                                &type_states,
                                ip,
                                instruction_stack.len(),
                                records,
                            );
                            let result =
                                emit_native_direct_operation_call_with_argument_tag_overrides(
                                    &mut builder,
                                    ptr,
                                    direct_operations[operation_index],
                                    continuation_codegen,
                                    ip,
                                    block_instruction_offsets[ip],
                                    &[left, right],
                                    &operand_types[argument_start..],
                                    &[tag, tag],
                                    &Type::Bool,
                                    &local_tags,
                                    &instruction_stack,
                                    &stack_tags,
                                )?;
                            stack.push(result);
                        } else {
                            let float_operands = operand_types.len() >= 2
                                && operand_types[operand_types.len() - 2] == Type::Float64;
                            if float_operands {
                                let left =
                                    builder.ins().bitcast(types::F64, MemFlagsData::new(), left);
                                let right =
                                    builder
                                        .ins()
                                        .bitcast(types::F64, MemFlagsData::new(), right);
                                let condition = match &instruction.op {
                                    Op::Equal => FloatCC::Equal,
                                    Op::NotEqual => FloatCC::NotEqual,
                                    Op::Less => FloatCC::LessThan,
                                    Op::LessEqual => FloatCC::LessThanOrEqual,
                                    Op::Greater => FloatCC::GreaterThan,
                                    Op::GreaterEqual => FloatCC::GreaterThanOrEqual,
                                    _ => unreachable!(),
                                };
                                let result = builder.ins().fcmp(condition, left, right);
                                stack.push(builder.ins().uextend(types::I64, result));
                            } else {
                                let condition = match &instruction.op {
                                    Op::Equal => IntCC::Equal,
                                    Op::NotEqual => IntCC::NotEqual,
                                    Op::Less => IntCC::SignedLessThan,
                                    Op::LessEqual => IntCC::SignedLessThanOrEqual,
                                    Op::Greater => IntCC::SignedGreaterThan,
                                    Op::GreaterEqual => IntCC::SignedGreaterThanOrEqual,
                                    _ => unreachable!(),
                                };
                                let result = builder.ins().icmp(condition, left, right);
                                stack.push(builder.ins().uextend(types::I64, result));
                            }
                        }
                    }
                    Op::Jump(target) => {
                        if *target <= ip
                            && self.loop_safepoint_functions[index]
                            && loop_backedge_allocates_arena_values(
                                function,
                                all_functions,
                                &self.arena_allocation_sites[index],
                                &self.reaches_arena_allocation,
                                ip,
                            )
                        {
                            let roots = loop_safepoint_roots(
                                function,
                                all_functions,
                                &type_states,
                                &live_locals_at_ip,
                                records,
                                ip,
                                *target,
                            )
                            .map_err(|blocker| {
                                format!("loop safepoint roots are unsupported: {blocker}")
                            })?;
                            let mut tags =
                                continuation_local_tags(function, &type_states, *target, records);
                            if let Some(Some(locals)) = type_states.locals_at_ip.get(*target) {
                                for slot in &roots {
                                    // A local that holds nothing here has the type it holds
                                    // elsewhere, and 0 for its handle.
                                    let ty = match &locals[*slot] {
                                        None | Some(Type::Unit) => &held_types[*slot],
                                        ty => ty,
                                    };
                                    if let Some(ty) = ty {
                                        tags[*slot] = continuation_tag(ty, records);
                                    }
                                    match ty {
                                        Some(Type::List(item)) if **item == Type::Text => {
                                            tags[*slot] = crate::NATIVE_SAFEPOINT_TEXT_LIST_TAG;
                                        }
                                        Some(Type::List(item)) if **item == Type::Float64 => {
                                            tags[*slot] = crate::NATIVE_SAFEPOINT_FLOAT_LIST_TAG;
                                        }
                                        Some(Type::List(item))
                                            if scalar_record_index(item, records).is_some() =>
                                        {
                                            tags[*slot] =
                                                crate::NATIVE_SAFEPOINT_SCALAR_RECORD_LIST_TAG;
                                        }
                                        Some(Type::List(item))
                                            if matches!(
                                                &**item,
                                                Type::Record(_) | Type::Map(_) | Type::Bytes
                                            ) =>
                                        {
                                            tags[*slot] = crate::NATIVE_SAFEPOINT_RECORD_LIST_TAG;
                                        }
                                        Some(Type::List(item))
                                            if matches!(**item, Type::Int | Type::Bool) =>
                                        {
                                            tags[*slot] = crate::NATIVE_SAFEPOINT_INT_LIST_TAG;
                                        }
                                        Some(ty) if collections::is_rows(ty) => {
                                            tags[*slot] = rows_safepoint_tag(ty);
                                        }
                                        Some(ty) if scalar_record_index(ty, records).is_some() => {
                                            tags[*slot] = crate::NATIVE_SAFEPOINT_SCALAR_RECORD_TAG;
                                        }
                                        Some(ty) if layout_record_index(ty, records).is_some() => {
                                            tags[*slot] = crate::NATIVE_SAFEPOINT_TYPED_BASE
                                                + crate::intern_type(ty);
                                        }
                                        // An `Option` or `Result` that holds a list is stored
                                        // again from its value, by its type.
                                        Some(ty @ (Type::Option(_) | Type::Result(_, _)))
                                            if type_holds_list(ty) =>
                                        {
                                            tags[*slot] = crate::NATIVE_SAFEPOINT_TYPED_BASE
                                                + crate::intern_type(ty);
                                        }
                                        _ => {}
                                    }
                                }
                            }
                            let turned = builder.create_block();
                            if loop_allocates_only_row_copies(
                                function,
                                &self.arena_allocation_sites[index],
                                ip,
                            ) {
                                let copied = builder.ins().load(
                                    types::I64,
                                    MemFlagsData::new(),
                                    arena_pointer,
                                    std::mem::offset_of!(NativeListArena, row_copy_bytes) as i32,
                                );
                                let due = builder.ins().icmp_imm_s(
                                    IntCC::SignedGreaterThanOrEqual,
                                    copied,
                                    crate::ROW_COPY_BYTES_DUE,
                                );
                                let enter = builder.create_block();
                                builder.set_cold_block(enter);
                                builder.ins().brif(due, enter, &[], turned, &[]);
                                builder.switch_to_block(enter);
                                builder.seal_block(enter);
                            }
                            let values: Vec<_> = roots
                                .iter()
                                .map(|slot| builder.use_var(local_vars[*slot]))
                                .collect();
                            let triples = emit_local_continuation_triples(
                                &mut builder,
                                ptr,
                                &roots,
                                &values,
                                &tags,
                            );
                            let count = builder.ins().iconst(types::I64, roots.len() as i64);
                            let call = builder.ins().call(
                                loop_safepoint,
                                &[
                                    arena_pointer,
                                    triples,
                                    count,
                                    depth_value,
                                    frame_mark_address,
                                ],
                            );
                            let failed = builder.inst_results(call)[0];
                            let zero = builder.ins().iconst(types::I32, 0);
                            let succeeded = builder.ins().icmp(IntCC::Equal, failed, zero);
                            let exit_args = step_exit_args(
                                &mut builder,
                                steps_var,
                                ip,
                                block_instruction_offsets[ip] + 1,
                            );
                            let resumed = builder.create_block();
                            builder
                                .ins()
                                .brif(succeeded, resumed, &[], fallback, &exit_args);
                            builder.switch_to_block(resumed);
                            builder.seal_block(resumed);
                            for (position, slot) in roots.iter().enumerate() {
                                let refreshed = builder.ins().load(
                                    types::I64,
                                    MemFlagsData::new(),
                                    triples,
                                    (position * 24 + 16) as i32,
                                );
                                builder.def_var(local_vars[*slot], refreshed);
                            }
                            builder.ins().jump(turned, &[]);
                            builder.switch_to_block(turned);
                            builder.seal_block(turned);
                        }
                        let completed_instructions = block_instruction_counts[block_for_ip[ip]];
                        let block_steps =
                            step_count_after(&mut builder, steps_var, completed_instructions);
                        builder.def_var(steps_var, block_steps);
                        let remaining_fuel =
                            fuel_count_after(&mut builder, fuel_var, completed_instructions);
                        builder.def_var(fuel_var, remaining_fuel);
                        let block_args: Vec<_> =
                            stack.iter().copied().map(BlockArg::Value).collect();
                        builder
                            .ins()
                            .jump(blocks[block_for_ip[*target]], &block_args);
                        continue;
                    }
                    Op::MakeFn(target) => {
                        let word = native_fn_immediate(*target)
                            .ok_or_else(|| "function index is too large".to_owned())?;
                        let value = builder.ins().iconst(types::I64, word);
                        stack.push(value);
                    }
                    Op::MakeClosure(target, captured) => {
                        let (target, captured) = (*target, *captured);
                        let mut values = Vec::with_capacity(captured);
                        for _ in 0..captured {
                            values.push(stack.pop().ok_or_else(|| "stack underflow".to_owned())?);
                        }
                        values.reverse();
                        let capture_types = stack_types[ip]
                            .as_ref()
                            .and_then(|types| types.get(types.len().checked_sub(captured)?..))
                            .ok_or_else(|| "missing closure capture types".to_owned())?;
                        let words_slot = builder.create_sized_stack_slot(StackSlotData::new(
                            StackSlotKind::ExplicitSlot,
                            (captured * 16) as u32,
                            3,
                        ));
                        let words_address = builder.ins().stack_addr(ptr, words_slot, 0);
                        for (position, (value, ty)) in values.iter().zip(capture_types).enumerate()
                        {
                            builder.ins().store(
                                MemFlagsData::new(),
                                *value,
                                words_address,
                                (position * 8) as i32,
                            );
                            // A record of native layout is a pointer to its words, not a handle.
                            let record_tag = match ty {
                                Type::Record(name) => records
                                    .iter()
                                    .position(|record| {
                                        record.name == *name
                                            && native_record_has_native_layout(record, records)
                                    })
                                    .and_then(native_record_bridge_tag),
                                _ => None,
                            };
                            let tag = builder.ins().iconst(
                                types::I64,
                                record_tag.unwrap_or_else(|| native_bridge_tag(ty)),
                            );
                            builder.ins().store(
                                MemFlagsData::new(),
                                tag,
                                words_address,
                                (captured * 8 + position * 8) as i32,
                            );
                        }
                        let tags_address = builder
                            .ins()
                            .iadd_imm_s(words_address, (captured * 8) as i64);
                        let target_value = builder.ins().iconst(types::I64, target as i64);
                        let count_value = builder.ins().iconst(types::I64, captured as i64);
                        let made = builder.ins().call(
                            make_function,
                            &[
                                arena_pointer,
                                target_value,
                                count_value,
                                words_address,
                                tags_address,
                            ],
                        );
                        let handle = builder.inst_results(made)[0];
                        let zero = builder.ins().iconst(types::I64, 0);
                        let made_ok = builder.ins().icmp(IntCC::NotEqual, handle, zero);
                        let created = builder.create_block();
                        let failed = builder.create_block();
                        builder.ins().brif(made_ok, created, &[], failed, &[]);
                        builder.switch_to_block(failed);
                        let local_tags =
                            continuation_local_tags(function, &type_states, ip, records);
                        let stack_tags = continuation_stack_tags(
                            &type_states,
                            ip,
                            instruction_stack.len(),
                            records,
                        );
                        emit_native_capture_exit(
                            &mut builder,
                            continuation_codegen,
                            ip,
                            block_instruction_offsets[ip],
                            &local_tags,
                            &instruction_stack,
                            &stack_tags,
                        );
                        builder.seal_block(failed);
                        builder.switch_to_block(created);
                        builder.seal_block(created);
                        stack.push(handle);
                    }
                    Op::List(guion_model::ListFunction::Argsort) => {
                        let list = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        let input_types = stack_types[ip]
                            .as_ref()
                            .ok_or_else(|| "missing argsort input type".to_owned())?;
                        let Some(Type::List(item_type)) = input_types.last() else {
                            return Err("missing argsort list type".to_owned());
                        };
                        let item_kind = native_list_kind(item_type)
                            .ok_or_else(|| "unsupported argsort item".to_owned())?;
                        let out_slot = builder.create_sized_stack_slot(StackSlotData::new(
                            StackSlotKind::ExplicitSlot,
                            16,
                            3,
                        ));
                        let out_address = builder.ins().stack_addr(ptr, out_slot, 0);
                        // The comparisons cost steps from the budget itself, so the fuel this
                        // function reserved and has not used is handed back first, as before a
                        // higher-order operation. The helper takes it only once it is sure to
                        // sort; this instruction counts as executed from then on.
                        let completed_instructions = block_instruction_counts[block_for_ip[ip]];
                        let completed_steps =
                            step_count_after(&mut builder, steps_var, completed_instructions);
                        let released_fuel =
                            fuel_count_after(&mut builder, fuel_var, completed_instructions);
                        let site_value = builder
                            .ins()
                            .iconst(types::I64, ((index as i64) << 32) | ip as i64);
                        let kind_value = builder.ins().iconst(types::I64, item_kind);
                        let call = builder.ins().call(
                            list_argsort,
                            &[
                                arena_pointer,
                                list,
                                kind_value,
                                site_value,
                                released_fuel,
                                out_address,
                            ],
                        );
                        let status = builder.inst_results(call)[0];
                        let zero = builder.ins().iconst(types::I64, 0);
                        let finished = builder.ins().icmp(IntCC::Equal, status, zero);
                        let done = builder.create_block();
                        let not_done = builder.create_block();
                        builder.ins().brif(finished, done, &[], not_done, &[]);
                        builder.switch_to_block(not_done);
                        let one = builder.ins().iconst(types::I64, 1);
                        let declined = builder.ins().icmp(IntCC::Equal, status, one);
                        let decline = builder.create_block();
                        let raised = builder.create_block();
                        builder.ins().brif(declined, decline, &[], raised, &[]);
                        builder.seal_block(not_done);
                        // Nothing ran: the VM makes the whole operation, with every error it
                        // would give.
                        builder.switch_to_block(decline);
                        let local_tags =
                            continuation_local_tags(function, &type_states, ip, records);
                        let stack_tags = continuation_stack_tags(
                            &type_states,
                            ip,
                            instruction_stack.len(),
                            records,
                        );
                        emit_native_capture_exit(
                            &mut builder,
                            continuation_codegen,
                            ip,
                            block_instruction_offsets[ip],
                            &local_tags,
                            &instruction_stack,
                            &stack_tags,
                        );
                        builder.seal_block(decline);
                        // The sort failed: the error is in the arena, and this instruction
                        // counts as executed.
                        builder.switch_to_block(raised);
                        let nested_steps =
                            builder
                                .ins()
                                .load(types::I64, MemFlagsData::new(), out_address, 8);
                        let spent = builder.ins().iadd(completed_steps, nested_steps);
                        builder.def_var(steps_var, spent);
                        let no_fuel = builder.ins().iconst(types::I64, 0);
                        builder.def_var(fuel_var, no_fuel);
                        let exit_args = step_exit_args(&mut builder, steps_var, ip, 0);
                        builder.ins().jump(fallback, &exit_args);
                        builder.seal_block(raised);
                        builder.switch_to_block(done);
                        builder.seal_block(done);
                        let nested_steps =
                            builder
                                .ins()
                                .load(types::I64, MemFlagsData::new(), out_address, 8);
                        let spent = builder.ins().iadd(completed_steps, nested_steps);
                        builder.def_var(steps_var, spent);
                        let no_fuel = builder.ins().iconst(types::I64, 0);
                        builder.def_var(fuel_var, no_fuel);
                        let result =
                            builder
                                .ins()
                                .load(types::I64, MemFlagsData::new(), out_address, 0);
                        stack.push(result);
                    }
                    host_op if native_host_op_code(host_op).is_some() => {
                        let code = native_host_op_code(host_op)
                            .ok_or_else(|| "unsupported higher-order operation".to_owned())?;
                        let host_list_op = native_host_list_op(host_op);
                        let kind = match host_op {
                            Op::HigherOrder(kind) => *kind,
                            _ => HigherOrderKind::MapList,
                        };
                        let fold = kind == HigherOrderKind::FoldList;
                        // A parallel operation's worker limit (or `Workers` record) is on top; it
                        // goes to the host where a fold's initial value goes.
                        let parallel = native_parallel_list_op(code);
                        let limit = if parallel {
                            Some(stack.pop().ok_or_else(|| "stack underflow".to_owned())?)
                        } else {
                            None
                        };
                        let function_value = if host_list_op.as_ref().is_some_and(|host| {
                            host.static_target.is_some() || !host.takes_function
                        }) {
                            builder.ins().iconst(types::I64, 0)
                        } else {
                            stack.pop().ok_or_else(|| "stack underflow".to_owned())?
                        };
                        let initial = if fold {
                            stack.pop().ok_or_else(|| "stack underflow".to_owned())?
                        } else if let Some(limit) = limit {
                            limit
                        } else {
                            builder.ins().iconst(types::I64, 0)
                        };
                        let list = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        let input_types = stack_types[ip]
                            .as_ref()
                            .ok_or_else(|| "missing higher-order input types".to_owned())?;
                        let list_position = input_types
                            .len()
                            .checked_sub(native_host_op_pops(host_op))
                            .ok_or_else(|| "higher-order stack underflow".to_owned())?;
                        let Some(Type::List(item_type)) = input_types.get(list_position) else {
                            return Err("missing higher-order list type".to_owned());
                        };
                        let result_type = stack_types
                            .get(ip + 1)
                            .and_then(Option::as_ref)
                            .and_then(|types| types.last())
                            .ok_or_else(|| "missing higher-order result type".to_owned())?;
                        // The element type, and what the result carries: the accumulator, the
                        // elements a map produces, or a Bool.
                        let carried = if parallel {
                            // What each worker returns.
                            match result_type {
                                Type::Result(ok, _) => match &**ok {
                                    Type::List(item) => (**item).clone(),
                                    _ => return Err("unexpected parallel result".to_owned()),
                                },
                                Type::List(item) => match &**item {
                                    Type::Result(ok, _) => (**ok).clone(),
                                    _ => return Err("unexpected parallel result".to_owned()),
                                },
                                _ => return Err("unexpected parallel result".to_owned()),
                            }
                        } else if code >= NATIVE_LIST_OP_SORT_BY {
                            (**item_type).clone()
                        } else {
                            match (&kind, result_type) {
                                (HigherOrderKind::MapList, Type::List(item)) => (**item).clone(),
                                (HigherOrderKind::TryMapList, Type::List(item)) => match &**item {
                                    Type::Result(ok, _) => (**ok).clone(),
                                    _ => return Err("unexpected higher-order result".to_owned()),
                                },
                                (HigherOrderKind::FilterList, _) => (**item_type).clone(),
                                (_, other) => other.clone(),
                            }
                        };
                        let types_word =
                            native_higher_order_types_word(item_type, &carried, records);
                        let out_slot = builder.create_sized_stack_slot(StackSlotData::new(
                            StackSlotKind::ExplicitSlot,
                            16,
                            3,
                        ));
                        let out_address = builder.ins().stack_addr(ptr, out_slot, 0);
                        // The elements run against the budget itself, so the fuel this function
                        // reserved and has not used is handed back first, as the interpreter
                        // does before it runs guest code. The helper takes it only once it is
                        // sure to run them; this instruction counts as executed from then on.
                        let completed_instructions = block_instruction_counts[block_for_ip[ip]];
                        let completed_steps =
                            step_count_after(&mut builder, steps_var, completed_instructions);
                        let released_fuel =
                            fuel_count_after(&mut builder, fuel_var, completed_instructions);
                        let site_value = builder
                            .ins()
                            .iconst(types::I64, ((index as i64) << 32) | ip as i64);
                        let kind_value = builder.ins().iconst(types::I64, code);
                        let types_value = builder.ins().iconst(types::I64, types_word);
                        let call = builder.ins().call(
                            higher_order,
                            &[
                                arena_pointer,
                                kind_value,
                                list,
                                initial,
                                function_value,
                                depth_value,
                                types_value,
                                site_value,
                                released_fuel,
                                out_address,
                            ],
                        );
                        let status = builder.inst_results(call)[0];
                        let zero = builder.ins().iconst(types::I64, 0);
                        let finished = builder.ins().icmp(IntCC::Equal, status, zero);
                        let done = builder.create_block();
                        let not_done = builder.create_block();
                        builder.ins().brif(finished, done, &[], not_done, &[]);
                        builder.switch_to_block(not_done);
                        let one = builder.ins().iconst(types::I64, 1);
                        let declined = builder.ins().icmp(IntCC::Equal, status, one);
                        let decline = builder.create_block();
                        let not_declined = builder.create_block();
                        builder
                            .ins()
                            .brif(declined, decline, &[], not_declined, &[]);
                        builder.switch_to_block(not_declined);
                        let two = builder.ins().iconst(types::I64, 2);
                        let failed = builder.ins().icmp(IntCC::Equal, status, two);
                        let raised = builder.create_block();
                        let overflowed = builder.create_block();
                        builder.ins().brif(failed, raised, &[], overflowed, &[]);
                        builder.seal_block(not_declined);
                        // Nothing ran: the VM makes the whole operation, with every error it
                        // would give.
                        builder.switch_to_block(decline);
                        let local_tags =
                            continuation_local_tags(function, &type_states, ip, records);
                        let stack_tags = continuation_stack_tags(
                            &type_states,
                            ip,
                            instruction_stack.len(),
                            records,
                        );
                        emit_native_capture_exit(
                            &mut builder,
                            continuation_codegen,
                            ip,
                            block_instruction_offsets[ip],
                            &local_tags,
                            &instruction_stack,
                            &stack_tags,
                        );
                        builder.seal_block(decline);
                        // The helper ran the operation and it failed: the error is in the arena,
                        // and this instruction counts as executed.
                        builder.switch_to_block(raised);
                        let nested_steps =
                            builder
                                .ins()
                                .load(types::I64, MemFlagsData::new(), out_address, 8);
                        let spent = builder.ins().iadd(completed_steps, nested_steps);
                        builder.def_var(steps_var, spent);
                        let no_fuel = builder.ins().iconst(types::I64, 0);
                        builder.def_var(fuel_var, no_fuel);
                        let exit_args = step_exit_args(&mut builder, steps_var, ip, 0);
                        builder.ins().jump(fallback, &exit_args);
                        builder.seal_block(raised);
                        // The elements ran and the result is not a machine word. It is in the
                        // arena, and the interpreter carries on after this instruction with it
                        // on the stack. The steps the elements used count for this function and
                        // nothing is given back.
                        builder.switch_to_block(overflowed);
                        let nested_steps =
                            builder
                                .ins()
                                .load(types::I64, MemFlagsData::new(), out_address, 8);
                        let spent = builder.ins().iadd(completed_steps, nested_steps);
                        builder.def_var(steps_var, spent);
                        let no_fuel = builder.ins().iconst(types::I64, 0);
                        builder.def_var(fuel_var, no_fuel);
                        let result_handle =
                            builder
                                .ins()
                                .load(types::I64, MemFlagsData::new(), out_address, 0);
                        let resume_ip = ip + 1;
                        let resume_locals =
                            continuation_local_tags(function, &type_states, resume_ip, records);
                        let mut resume_stack = stack.clone();
                        let mut resume_tags =
                            continuation_stack_tags(&type_states, ip, resume_stack.len(), records);
                        resume_stack.push(result_handle);
                        resume_tags.push(NATIVE_BRIDGE_TAG_HANDLE);
                        let captured = emit_native_continuation_capture(
                            &mut builder,
                            continuation_codegen.pointer_type,
                            continuation_codegen.capture,
                            continuation_codegen.arena,
                            continuation_codegen.function_index,
                            resume_ip,
                            continuation_codegen.depth,
                            continuation_codegen.local_vars,
                            continuation_codegen.live_locals_at_ip,
                            continuation_codegen.capture_int2,
                            continuation_codegen.capture_fixed,
                            &resume_locals,
                            &resume_stack,
                            &resume_tags,
                            -1,
                        );
                        let zero_status = builder.ins().iconst(types::I32, 0);
                        let captured = builder.ins().icmp(IntCC::NotEqual, captured, zero_status);
                        let fault_ip = builder.ins().iconst(types::I64, ip as i64);
                        let none_completed = builder.ins().iconst(types::I64, 0);
                        let fallback_args = step_exit_args(&mut builder, steps_var, ip, 0);
                        builder.ins().brif(
                            captured,
                            continuation_codegen.continuation_exit,
                            &[BlockArg::Value(fault_ip), BlockArg::Value(none_completed)],
                            continuation_codegen.fallback,
                            &fallback_args,
                        );
                        builder.seal_block(overflowed);
                        builder.seal_block(not_done);
                        builder.switch_to_block(done);
                        builder.seal_block(done);
                        // The elements ran their own steps against the budget; they count as
                        // this function's, so an abandoned run gives them back.
                        let nested_steps =
                            builder
                                .ins()
                                .load(types::I64, MemFlagsData::new(), out_address, 8);
                        let spent = builder.ins().iadd(completed_steps, nested_steps);
                        builder.def_var(steps_var, spent);
                        let no_fuel = builder.ins().iconst(types::I64, 0);
                        builder.def_var(fuel_var, no_fuel);
                        let result =
                            builder
                                .ins()
                                .load(types::I64, MemFlagsData::new(), out_address, 0);
                        stack.push(result);
                    }
                    Op::Call(_, _) | Op::CallFn(_) => {
                        let (static_target, argc): (Option<usize>, &usize) = match &instruction.op {
                            Op::Call(target, argc) => (Some(*target), argc),
                            Op::CallFn(argc) => (None, argc),
                            _ => unreachable!(),
                        };
                        // A callee that lets go of its names for a map before it updates it
                        // is told which of its map arguments are held outside it.
                        let mut lent = None;
                        if let Some(target) =
                            static_target.filter(|target| self.map_releasing[*target])
                        {
                            let input_types = stack_types[ip]
                                .as_ref()
                                .ok_or_else(|| "missing call input types".to_owned())?;
                            let start = stack
                                .len()
                                .checked_sub(*argc)
                                .ok_or_else(|| "stack underflow".to_owned())?;
                            // The interpreter lets go of the names a call's result replaces.
                            let next = function.code.get(ip + 1).map(|next| &next.op);
                            let lets_go = |slot: usize, ty: &Type| {
                                matches!(ty, Type::Map(_) | Type::List(_) | Type::Text)
                                    && match next {
                                        Some(Op::Return) => true,
                                        Some(Op::Store(stored)) => *stored == slot,
                                        _ => false,
                                    }
                            };
                            let parameters = &all_functions[target].parameters;
                            for (argument, ty) in parameters.iter().enumerate() {
                                if !matches!(ty, Type::Map(_)) {
                                    continue;
                                }
                                let map = stack[start + argument];
                                let mut held = Vec::new();
                                let mut unseen =
                                    if constants_contain_value(all_functions, ty, records) {
                                        crate::VALUE_MAY_BE_CONSTANT
                                    } else {
                                        0
                                    };
                                for (slot, local) in held_types.iter().enumerate() {
                                    let Some(local) = local else { continue };
                                    if matches!(local, Type::Fn(_, _)) {
                                        unseen |= crate::VALUE_MAY_BE_HELD;
                                    }
                                    if !lets_go(slot, local) {
                                        held.push((local, builder.use_var(local_vars[slot])));
                                    }
                                }
                                held.extend(
                                    input_types[..start]
                                        .iter()
                                        .zip(stack[..start].iter().copied()),
                                );
                                let holds = collection_helper(
                                    &mut self.module,
                                    builder.func,
                                    emit_rows::HOLDS_VALUE,
                                );
                                let mut found = emit_rows::emit_value_holders(
                                    &mut builder,
                                    holds,
                                    arena_pointer,
                                    map,
                                    ty,
                                    &held,
                                    records,
                                );
                                if unseen != 0 {
                                    found = builder.ins().bor_imm_s(found, unseen);
                                }
                                let lend = collection_helper(
                                    &mut self.module,
                                    builder.func,
                                    emit_rows::LEND,
                                );
                                let call = builder.ins().call(lend, &[arena_pointer, map, found]);
                                let before = builder.inst_results(call)[0];
                                let told = builder.ins().icmp_imm_s(
                                    IntCC::SignedGreaterThanOrEqual,
                                    before,
                                    0,
                                );
                                let success = builder.create_block();
                                let failure = builder.create_block();
                                builder.ins().brif(told, success, &[], failure, &[]);
                                builder.switch_to_block(failure);
                                let local_tags =
                                    continuation_local_tags(function, &type_states, ip, records);
                                let stack_tags = continuation_stack_tags(
                                    &type_states,
                                    ip,
                                    instruction_stack.len(),
                                    records,
                                );
                                emit_native_capture_exit(
                                    &mut builder,
                                    continuation_codegen,
                                    ip,
                                    block_instruction_offsets[ip],
                                    &local_tags,
                                    &instruction_stack,
                                    &stack_tags,
                                );
                                builder.seal_block(failure);
                                builder.switch_to_block(success);
                                builder.seal_block(success);
                                lent.get_or_insert(before);
                            }
                        }
                        let completed_instructions = block_instruction_counts[block_for_ip[ip]];
                        let steps =
                            step_count_after(&mut builder, steps_var, completed_instructions);
                        let fuel_before_call = builder.use_var(fuel_var);
                        let remaining_fuel =
                            fuel_count_after(&mut builder, fuel_var, completed_instructions);
                        builder.def_var(fuel_var, remaining_fuel);
                        if let Some(target) = static_target {
                            function_ids
                                .get(target)
                                .and_then(|function_id| *function_id)
                                .ok_or_else(|| "callee is not native".to_owned())?;
                        }
                        // The function value is on top of the stack, over its arguments.
                        let function_value = if static_target.is_none() {
                            Some(stack.pop().ok_or_else(|| "stack underflow".to_owned())?)
                        } else {
                            None
                        };
                        let mut call_args = Vec::with_capacity(*argc);
                        for _ in 0..*argc {
                            call_args
                                .push(stack.pop().ok_or_else(|| "stack underflow".to_owned())?);
                        }
                        call_args.reverse();
                        // A call through a function value: the target is read from the value at
                        // run time, and its captured values come first in the argument array.
                        let value_call = match function_value {
                            None => None,
                            Some(function_value) => {
                                let Some(Type::Fn(parameters, result)) =
                                    stack_types[ip].as_ref().and_then(|types| types.last())
                                else {
                                    return Err("missing function value type".to_owned());
                                };
                                let signature =
                                    native_fn_signature_word(parameters, result, records)
                                        .ok_or_else(|| {
                                            "unsupported function value type".to_owned()
                                        })?;
                                let args_slot =
                                    builder.create_sized_stack_slot(StackSlotData::new(
                                        StackSlotKind::ExplicitSlot,
                                        ((self.max_captured + *argc).max(1) * 8) as u32,
                                        3,
                                    ));
                                let meta_slot = builder.create_sized_stack_slot(
                                    StackSlotData::new(StackSlotKind::ExplicitSlot, 16, 3),
                                );
                                let args_address = builder.ins().stack_addr(ptr, args_slot, 0);
                                let meta_address = builder.ins().stack_addr(ptr, meta_slot, 0);
                                let argument_count = builder.ins().iconst(types::I64, *argc as i64);
                                let signature = builder.ins().iconst(types::I64, signature);
                                let resolved = builder.ins().call(
                                    resolve_function,
                                    &[
                                        arena_pointer,
                                        function_value,
                                        argument_count,
                                        signature,
                                        args_address,
                                        meta_address,
                                    ],
                                );
                                let entry_address = builder.inst_results(resolved)[0];
                                let zero = builder.ins().iconst(types::I64, 0);
                                let found =
                                    builder.ins().icmp(IntCC::NotEqual, entry_address, zero);
                                let resolved_ok = builder.create_block();
                                let unresolved = builder.create_block();
                                builder.ins().brif(found, resolved_ok, &[], unresolved, &[]);
                                // No machine code for the target, or a value the table does not
                                // know: the VM makes the call, with every error it would give.
                                builder.switch_to_block(unresolved);
                                // The VM runs this instruction itself, so the fuel is still
                                // the function's: the exit counts the instructions before it.
                                builder.def_var(fuel_var, fuel_before_call);
                                let local_tags =
                                    continuation_local_tags(function, &type_states, ip, records);
                                let stack_tags = continuation_stack_tags(
                                    &type_states,
                                    ip,
                                    instruction_stack.len(),
                                    records,
                                );
                                emit_native_capture_exit(
                                    &mut builder,
                                    continuation_codegen,
                                    ip,
                                    block_instruction_offsets[ip],
                                    &local_tags,
                                    &instruction_stack,
                                    &stack_tags,
                                );
                                builder.seal_block(unresolved);
                                builder.switch_to_block(resolved_ok);
                                builder.seal_block(resolved_ok);
                                let captured_count = builder.ins().load(
                                    types::I64,
                                    MemFlagsData::new(),
                                    meta_address,
                                    0,
                                );
                                let target_index = builder.ins().load(
                                    types::I64,
                                    MemFlagsData::new(),
                                    meta_address,
                                    8,
                                );
                                let captured_bytes = builder.ins().ishl_imm_s(captured_count, 3);
                                let arguments_start =
                                    builder.ins().iadd(args_address, captured_bytes);
                                for (argument_index, argument) in call_args.iter().enumerate() {
                                    builder.ins().store(
                                        MemFlagsData::new(),
                                        *argument,
                                        arguments_start,
                                        (argument_index * 8) as i32,
                                    );
                                }
                                Some((args_address, entry_address, target_index, result))
                            }
                        };
                        let output_slot = builder.create_sized_stack_slot(StackSlotData::new(
                            StackSlotKind::ExplicitSlot,
                            ((max_result_words + 5) * 8) as u32,
                            3,
                        ));
                        let args_address = if let Some((args_address, _, _, _)) = value_call {
                            args_address
                        } else {
                            let args_slot = builder.create_sized_stack_slot(StackSlotData::new(
                                StackSlotKind::ExplicitSlot,
                                ((*argc).max(1).saturating_mul(8)) as u32,
                                3,
                            ));
                            let args_address = builder.ins().stack_addr(ptr, args_slot, 0);
                            for (argument_index, argument) in call_args.iter().enumerate() {
                                builder.ins().store(
                                    MemFlagsData::new(),
                                    *argument,
                                    args_address,
                                    (argument_index * 8) as i32,
                                );
                            }
                            args_address
                        };
                        let child_output = builder.ins().stack_addr(ptr, output_slot, 0);
                        let child_metadata = builder.ins().iadd_imm_s(
                            child_output,
                            (max_result_words.saturating_sub(1) * 8) as i64,
                        );
                        let trace_offset = builder.ins().ishl_imm_s(depth_value, 4);
                        let trace_frame = builder.ins().iadd(trace_pointer, trace_offset);
                        let current_function = builder
                            .ins()
                            .iconst(types::I64, index.min(i64::MAX as usize) as i64);
                        let call_ip = builder.ins().iconst(types::I64, ip as i64);
                        builder
                            .ins()
                            .store(MemFlagsData::new(), current_function, trace_frame, 0);
                        builder
                            .ins()
                            .store(MemFlagsData::new(), call_ip, trace_frame, 8);
                        let child_depth = builder.ins().iadd_imm_s(depth_value, 1);
                        builder.ins().store(
                            MemFlagsData::new(),
                            child_depth,
                            trace_length_pointer,
                            0,
                        );
                        let depth_exceeded = builder.ins().icmp(
                            IntCC::SignedGreaterThanOrEqual,
                            child_depth,
                            depth_limit,
                        );
                        let allowed_depth = builder.create_block();
                        let too_deep = builder.create_block();
                        builder
                            .ins()
                            .brif(depth_exceeded, too_deep, &[], allowed_depth, &[]);
                        builder.switch_to_block(too_deep);
                        let unused_fuel = builder.use_var(fuel_var);
                        store_output(&mut builder, output_pointer, 5, unused_fuel);
                        let target_span = builder.ins().iconst(types::I64, 0);
                        let calls = builder.use_var(native_calls_var);
                        let exit_target = match (static_target, value_call) {
                            (Some(target), _) => builder.ins().iconst(types::I64, target as i64),
                            (None, Some((_, _, target_index, _))) => target_index,
                            (None, None) => return Err("missing function value call".to_owned()),
                        };
                        emit_exit_dynamic(
                            &mut builder,
                            output_pointer,
                            5,
                            steps,
                            target_span,
                            exit_target,
                            calls,
                        );
                        builder.switch_to_block(allowed_depth);
                        let handed_fuel = builder.use_var(fuel_var);
                        store_output(&mut builder, child_metadata, 5, handed_fuel);
                        let call_arguments = [
                            args_address,
                            child_output,
                            budget_pointer,
                            child_depth,
                            depth_limit,
                            trace_pointer,
                            arena_pointer,
                        ];
                        // A callee that decides by who holds a list it was handed (see
                        // `owner_tracked_update`) reads the list's `owned` mark as "nothing outside
                        // the callee holds it". A list this function still holds (in a local, on
                        // its stack, or as another argument) is marked as not owned for the call,
                        // and the mark is put back after it.
                        // A call through a function value may reach such a callee too: its list
                        // arguments are marked the same way, by the value's parameter types (the
                        // function value is on top of the stack, above them).
                        let mut owner_marks = Vec::new();
                        let marked_call = match static_target {
                            Some(target) if self.owner_sensitive[target] => {
                                Some((all_functions[target].parameters.clone(), call_args.len()))
                            }
                            Some(_) => None,
                            None => match stack_types[ip].as_ref().and_then(|types| types.last()) {
                                Some(Type::Fn(parameters, _)) => {
                                    Some((parameters.clone(), call_args.len() + 1))
                                }
                                _ => None,
                            },
                        };
                        if let Some((parameters, followed_argc)) = marked_call {
                            let locals = type_states
                                .locals_at_ip
                                .get(ip)
                                .and_then(Option::as_ref)
                                .ok_or_else(|| "missing local types".to_owned())?;
                            let caller_stack_types = stack_types[ip]
                                .as_ref()
                                .ok_or_else(|| "missing stack types".to_owned())?;
                            for (argument_index, argument) in call_args.iter().enumerate() {
                                let Some(list_type) =
                                    parameters.get(argument_index).filter(|ty| {
                                        matches!(ty, Type::Array(_))
                                            || matches!(ty, Type::List(item) if owner_tracked_item(item, false))
                                    })
                                else {
                                    continue;
                                };
                                let owned_offset = if matches!(list_type, Type::Array(_)) {
                                    NATIVE_ARRAY_OWNED_OFFSET
                                } else {
                                    NATIVE_LIST_OWNED_OFFSET
                                };
                                let mut holders = Vec::new();
                                for (slot, ty) in locals.iter().enumerate() {
                                    if ty.as_ref() == Some(list_type) {
                                        holders.push(builder.use_var(local_vars[slot]));
                                    }
                                }
                                for (below, ty) in stack.iter().zip(caller_stack_types.iter()) {
                                    if ty == list_type {
                                        holders.push(*below);
                                    }
                                }
                                for (other_index, other) in call_args.iter().enumerate() {
                                    if other_index != argument_index
                                        && parameters.get(other_index) == Some(list_type)
                                    {
                                        holders.push(*other);
                                    }
                                }
                                let mut held = builder.ins().iconst(types::I8, 0);
                                for holder in holders {
                                    let same = builder.ins().icmp(IntCC::Equal, holder, *argument);
                                    held = builder.ins().bor(held, same);
                                }
                                let saved = builder.ins().load(
                                    types::I8,
                                    MemFlagsData::new(),
                                    *argument,
                                    owned_offset,
                                );
                                let cleared = builder.ins().iconst(types::I8, 0);
                                // An argument this function does not follow (read out of a list
                                // or a record, say) may be held where the marks do not look.
                                let marked = if call_argument_followed(
                                    function,
                                    all_functions,
                                    ip,
                                    argument_index,
                                    followed_argc,
                                    matches!(list_type, Type::Array(_)),
                                ) {
                                    builder.ins().select(held, cleared, saved)
                                } else {
                                    cleared
                                };
                                builder.ins().store(
                                    MemFlagsData::new(),
                                    marked,
                                    *argument,
                                    owned_offset,
                                );
                                owner_marks.push((*argument, saved, owned_offset));
                            }
                        }
                        let result = match (static_target, value_call) {
                            (Some(target), _) => {
                                let callee = direct_function_refs[target]
                                    .or(native_function_refs[target])
                                    .ok_or_else(|| "callee is not native".to_owned())?;
                                builder.ins().call(callee, &call_arguments)
                            }
                            (None, Some((_, entry_address, _, _))) => {
                                let mut entry_signature =
                                    Signature::new(self.module.target_config().default_call_conv);
                                for _ in 0..3 {
                                    entry_signature.params.push(AbiParam::new(ptr));
                                }
                                entry_signature.params.push(AbiParam::new(types::I64));
                                entry_signature.params.push(AbiParam::new(types::I64));
                                entry_signature.params.push(AbiParam::new(ptr));
                                entry_signature.params.push(AbiParam::new(ptr));
                                entry_signature.returns.push(AbiParam::new(types::I32));
                                let entry_signature = builder.import_signature(entry_signature);
                                builder.ins().call_indirect(
                                    entry_signature,
                                    entry_address,
                                    &call_arguments,
                                )
                            }
                            (None, None) => return Err("missing function value call".to_owned()),
                        };
                        let status = builder.inst_results(result)[0];
                        let returned_fuel = builder.ins().load(
                            types::I64,
                            MemFlagsData::new(),
                            child_metadata,
                            5 * 8,
                        );
                        builder.def_var(fuel_var, returned_fuel);
                        let zero_status = builder.ins().iconst(types::I32, 0);
                        let succeeded = builder.ins().icmp(IntCC::Equal, status, zero_status);
                        let success = builder.create_block();
                        let failure = builder.create_block();
                        builder.ins().brif(succeeded, success, &[], failure, &[]);

                        builder.switch_to_block(failure);
                        let local_tags =
                            continuation_local_tags(function, &type_states, ip, records);
                        let stack_tags =
                            continuation_stack_tags(&type_states, ip, stack.len(), records);
                        let _ = emit_native_continuation_capture(
                            &mut builder,
                            ptr,
                            capture_vm_continuation,
                            arena_pointer,
                            index,
                            ip + 1,
                            depth_value,
                            &local_vars,
                            continuation_codegen.live_locals_at_ip,
                            capture_vm_continuation_int2,
                            capture_vm_continuation_fixed,
                            &local_tags,
                            &stack,
                            &stack_tags,
                            ip.min(i64::MAX as usize) as i64,
                        );
                        let unused_fuel = builder.use_var(fuel_var);
                        store_output(&mut builder, output_pointer, 5, unused_fuel);
                        let child_steps =
                            builder
                                .ins()
                                .load(types::I64, MemFlagsData::new(), child_metadata, 8);
                        let total_steps = builder.ins().iadd(steps, child_steps);
                        let fault_ip =
                            builder
                                .ins()
                                .load(types::I64, MemFlagsData::new(), child_metadata, 16);
                        let fault_function =
                            builder
                                .ins()
                                .load(types::I64, MemFlagsData::new(), child_metadata, 24);
                        store_output(&mut builder, output_pointer, 2, fault_ip);
                        store_output(&mut builder, output_pointer, 3, fault_function);
                        store_output(&mut builder, output_pointer, 1, total_steps);
                        let child_calls =
                            builder
                                .ins()
                                .load(types::I64, MemFlagsData::new(), child_metadata, 32);
                        let parent_calls = builder.use_var(native_calls_var);
                        let total_calls = builder.ins().iadd(parent_calls, child_calls);
                        store_output(&mut builder, output_pointer, 4, total_calls);
                        builder.ins().return_(&[status]);

                        builder.switch_to_block(success);
                        if let Some(before) = lent {
                            let unlend = collection_helper(
                                &mut self.module,
                                builder.func,
                                emit_rows::UNLEND,
                            );
                            builder.ins().call(unlend, &[arena_pointer, before]);
                        }
                        for (argument, saved, owned_offset) in owner_marks {
                            builder
                                .ins()
                                .store(MemFlagsData::new(), saved, argument, owned_offset);
                        }
                        builder.ins().store(
                            MemFlagsData::new(),
                            depth_value,
                            trace_length_pointer,
                            0,
                        );
                        let child_steps =
                            builder
                                .ins()
                                .load(types::I64, MemFlagsData::new(), child_metadata, 8);
                        let total_steps = builder.ins().iadd(steps, child_steps);
                        builder.def_var(steps_var, total_steps);
                        let child_calls =
                            builder
                                .ins()
                                .load(types::I64, MemFlagsData::new(), child_metadata, 32);
                        let parent_calls = builder.use_var(native_calls_var);
                        let total_calls = builder.ins().iadd(parent_calls, child_calls);
                        builder.def_var(native_calls_var, total_calls);
                        let callee_result = match (static_target, value_call) {
                            (Some(target), _) => &all_functions[target].result,
                            (None, Some((_, _, _, result))) => &**result,
                            (None, None) => return Err("missing function value call".to_owned()),
                        };
                        // Only records with a plain numeric layout come back as a field block; any
                        // other record (for example one holding Text) returns a single handle.
                        let callee_record = match callee_result {
                            Type::Record(name) => Some(
                                records
                                    .iter()
                                    .find(|record| record.name == *name)
                                    .ok_or_else(|| {
                                        "callee record result definition is missing".to_owned()
                                    })?,
                            ),
                            _ => None,
                        };
                        let value = if let Some(definition) = callee_record
                            .filter(|record| native_record_has_native_layout(record, records))
                        {
                            let fields = native_record_words(definition, records)
                                .ok_or_else(|| "native record layout is missing".to_owned())?;
                            let descriptor_slot = builder.create_sized_stack_slot(
                                StackSlotData::new(StackSlotKind::ExplicitSlot, 16, 3),
                            );
                            let descriptor = builder.ins().stack_addr(ptr, descriptor_slot, 0);
                            builder.ins().store(
                                MemFlagsData::new(),
                                child_output,
                                descriptor,
                                std::mem::offset_of!(NativeRecord, fields) as i32,
                            );
                            let field_count = builder.ins().iconst(types::I64, fields as i64);
                            builder.ins().store(
                                MemFlagsData::new(),
                                field_count,
                                descriptor,
                                std::mem::offset_of!(NativeRecord, len) as i32,
                            );
                            descriptor
                        } else {
                            builder
                                .ins()
                                .load(types::I64, MemFlagsData::new(), child_output, 0)
                        };
                        stack.push(value);
                        builder.seal_block(success);
                        builder.seal_block(failure);
                    }
                    Op::JumpIfFalse(target) => {
                        let completed_instructions = block_instruction_counts[block_for_ip[ip]];
                        let block_steps =
                            step_count_after(&mut builder, steps_var, completed_instructions);
                        builder.def_var(steps_var, block_steps);
                        let remaining_fuel =
                            fuel_count_after(&mut builder, fuel_var, completed_instructions);
                        builder.def_var(fuel_var, remaining_fuel);
                        let value = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        if let Some(counter) = count_guest_branch {
                            builder.ins().call(counter, &[arena_pointer]);
                        }
                        let zero = builder.ins().iconst(types::I64, 0);
                        let condition = builder.ins().icmp(IntCC::NotEqual, value, zero);
                        let next = ip + 1;
                        let branch_args: Vec<_> =
                            stack.iter().copied().map(BlockArg::Value).collect();
                        builder.ins().brif(
                            condition,
                            blocks[block_for_ip[next]],
                            &branch_args,
                            blocks[block_for_ip[*target]],
                            &branch_args,
                        );
                        continue;
                    }
                    Op::JsonSetLocal(slot) => {
                        let input_types = stack_types[ip]
                            .as_ref()
                            .ok_or_else(|| "missing JSON set local input types".to_owned())?;
                        let value = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        let key = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        let object = builder.use_var(local_vars[*slot]);
                        let locals_at_ip = type_states
                            .locals_at_ip
                            .get(ip)
                            .and_then(Option::as_ref)
                            .ok_or_else(|| "missing JSON set local types".to_owned())?;
                        let live_aliases = live_locals_at_ip
                            .get(ip)
                            .ok_or_else(|| "missing JSON set local liveness".to_owned())?;
                        let mut alias_count = builder.ins().iconst(types::I64, 0);
                        let mut safe_alias_analysis = true;
                        for (local, ty) in locals_at_ip.iter().enumerate() {
                            let Some(ty) = ty.as_ref() else {
                                continue;
                            };
                            let local_is_live = local == *slot || live_aliases.contains(&local);
                            if !local_is_live {
                                continue;
                            }
                            if may_hide_json_handle_in_native_value(ty) && *ty != Type::Json {
                                safe_alias_analysis = false;
                            }
                            if *ty == Type::Json {
                                let local_value = builder.use_var(local_vars[local]);
                                let aliases_object =
                                    builder.ins().icmp(IntCC::Equal, local_value, object);
                                let alias_bit = builder.ins().uextend(types::I64, aliases_object);
                                alias_count = builder.ins().iadd(alias_count, alias_bit);
                            }
                        }
                        for (stack_index, ty) in input_types.iter().enumerate() {
                            if may_hide_json_handle_in_native_value(ty) && *ty != Type::Json {
                                safe_alias_analysis = false;
                            }
                            if *ty == Type::Json {
                                let stack_value = instruction_stack[stack_index];
                                let aliases_object =
                                    builder.ins().icmp(IntCC::Equal, stack_value, object);
                                let alias_bit = builder.ins().uextend(types::I64, aliases_object);
                                alias_count = builder.ins().iadd(alias_count, alias_bit);
                            }
                        }
                        let one = builder.ins().iconst(types::I64, 1);
                        let exactly_one_reference =
                            builder.ins().icmp(IntCC::Equal, alias_count, one);
                        let unique_target = if safe_alias_analysis {
                            builder.ins().uextend(types::I64, exactly_one_reference)
                        } else {
                            builder.ins().iconst(types::I64, 0)
                        };
                        let arguments = [object, key, value, unique_target];
                        let argument_types = [Type::Json, Type::Text, Type::Json, Type::Bool];
                        let local_tags =
                            continuation_local_tags(function, &type_states, ip, records);
                        let stack_tags = continuation_stack_tags(
                            &type_states,
                            ip,
                            instruction_stack.len(),
                            records,
                        );
                        let operation_index = native_direct_operation_index(&instruction.op)
                            .ok_or_else(|| "missing native JSON set local operation".to_owned())?;
                        let updated = emit_native_direct_operation_call(
                            &mut builder,
                            ptr,
                            direct_operations[operation_index],
                            continuation_codegen,
                            ip,
                            block_instruction_offsets[ip],
                            &arguments,
                            &argument_types,
                            &Type::Json,
                            &local_tags,
                            &instruction_stack,
                            &stack_tags,
                        )?;
                        builder.def_var(local_vars[*slot], updated);
                    }
                    Op::ArraySetLocal(slot) => {
                        // `set a = array_set(a, i, v)`: the array kernel on the local's array,
                        // whose handle the local then holds. The bridge takes the array out of
                        // its handle (the holder plan proves the local is its only holder).
                        let input_types = stack_types[ip]
                            .as_ref()
                            .ok_or_else(|| "missing array set local input types".to_owned())?;
                        let value_type = input_types
                            .last()
                            .ok_or_else(|| "missing array set local value type".to_owned())?
                            .clone();
                        let value = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        let index = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        let array = builder.use_var(local_vars[*slot]);
                        let array_type = type_states
                            .locals_at_ip
                            .get(ip)
                            .and_then(Option::as_ref)
                            .and_then(|locals| locals.get(*slot))
                            .and_then(Option::as_ref)
                            .ok_or_else(|| "missing array set local type".to_owned())?
                            .clone();
                        if array_plan[ip] & ARRAY_PLAN_AT_RUN_TIME != 0 {
                            let locals = type_states
                                .locals_at_ip
                                .get(ip)
                                .and_then(Option::as_ref)
                                .ok_or_else(|| "missing local types".to_owned())?;
                            let mut holders = Vec::new();
                            for (other, ty) in locals.iter().enumerate() {
                                if other != *slot && ty.as_ref() == Some(&array_type) {
                                    holders.push(builder.use_var(local_vars[other]));
                                }
                            }
                            for (below, ty) in stack.iter().zip(input_types.iter()) {
                                if *ty == array_type {
                                    holders.push(*below);
                                }
                            }
                            let sole = emit_sole_holder(
                                &mut builder,
                                array,
                                &holders,
                                NATIVE_ARRAY_OWNED_OFFSET,
                            );
                            builder.ins().store(
                                MemFlagsData::new(),
                                sole,
                                arena_pointer,
                                std::mem::offset_of!(NativeListArena, array_sole_operands) as i32,
                            );
                        }
                        let arguments = [array, index, value];
                        let argument_types = [array_type.clone(), Type::Int, value_type];
                        let local_tags =
                            continuation_local_tags(function, &type_states, ip, records);
                        let stack_tags = continuation_stack_tags(
                            &type_states,
                            ip,
                            instruction_stack.len(),
                            records,
                        );
                        let operation_index = native_direct_operation_index(&instruction.op)
                            .ok_or_else(|| "missing native array set local operation".to_owned())?;
                        let updated = emit_native_direct_operation_call(
                            &mut builder,
                            ptr,
                            direct_operations[operation_index],
                            continuation_codegen,
                            ip,
                            block_instruction_offsets[ip],
                            &arguments,
                            &argument_types,
                            &array_type,
                            &local_tags,
                            &instruction_stack,
                            &stack_tags,
                        )?;
                        builder.def_var(local_vars[*slot], updated);
                    }
                    Op::JsonPushLocal(slot) => {
                        let input_types = stack_types[ip]
                            .as_ref()
                            .ok_or_else(|| "missing JSON push local input types".to_owned())?;
                        let value = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        let array = builder.use_var(local_vars[*slot]);
                        let locals_at_ip = type_states
                            .locals_at_ip
                            .get(ip)
                            .and_then(Option::as_ref)
                            .ok_or_else(|| "missing JSON push local types".to_owned())?;
                        let live_aliases = live_locals_at_ip
                            .get(ip)
                            .ok_or_else(|| "missing JSON push local liveness".to_owned())?;
                        let mut alias_count = builder.ins().iconst(types::I64, 0);
                        let mut safe_alias_analysis = true;
                        for (local, ty) in locals_at_ip.iter().enumerate() {
                            let Some(ty) = ty.as_ref() else {
                                continue;
                            };
                            let local_is_live = local == *slot || live_aliases.contains(&local);
                            if !local_is_live {
                                continue;
                            }
                            if may_hide_json_handle_in_native_value(ty) && *ty != Type::Json {
                                safe_alias_analysis = false;
                            }
                            if *ty == Type::Json {
                                let local_value = builder.use_var(local_vars[local]);
                                let aliases_array =
                                    builder.ins().icmp(IntCC::Equal, local_value, array);
                                let alias_bit = builder.ins().uextend(types::I64, aliases_array);
                                alias_count = builder.ins().iadd(alias_count, alias_bit);
                            }
                        }
                        for (stack_index, ty) in input_types.iter().enumerate() {
                            if may_hide_json_handle_in_native_value(ty) && *ty != Type::Json {
                                safe_alias_analysis = false;
                            }
                            if *ty == Type::Json {
                                let stack_value = instruction_stack[stack_index];
                                let aliases_array =
                                    builder.ins().icmp(IntCC::Equal, stack_value, array);
                                let alias_bit = builder.ins().uextend(types::I64, aliases_array);
                                alias_count = builder.ins().iadd(alias_count, alias_bit);
                            }
                        }
                        let one = builder.ins().iconst(types::I64, 1);
                        let exactly_one_reference =
                            builder.ins().icmp(IntCC::Equal, alias_count, one);
                        let unique_target = if safe_alias_analysis {
                            builder.ins().uextend(types::I64, exactly_one_reference)
                        } else {
                            builder.ins().iconst(types::I64, 0)
                        };
                        let arguments = [array, value, unique_target];
                        let argument_types = [Type::Json, Type::Json, Type::Bool];
                        let local_tags =
                            continuation_local_tags(function, &type_states, ip, records);
                        let stack_tags = continuation_stack_tags(
                            &type_states,
                            ip,
                            instruction_stack.len(),
                            records,
                        );
                        let operation_index = native_direct_operation_index(&instruction.op)
                            .ok_or_else(|| "missing native JSON push local operation".to_owned())?;
                        let updated = emit_native_direct_operation_call(
                            &mut builder,
                            ptr,
                            direct_operations[operation_index],
                            continuation_codegen,
                            ip,
                            block_instruction_offsets[ip],
                            &arguments,
                            &argument_types,
                            &Type::Json,
                            &local_tags,
                            &instruction_stack,
                            &stack_tags,
                        )?;
                        builder.def_var(local_vars[*slot], updated);
                    }
                    Op::WriteTextAtomic => {
                        let local_tags =
                            continuation_local_tags(function, &type_states, ip, records);
                        let stack_tags = continuation_stack_tags(
                            &type_states,
                            ip,
                            instruction_stack.len(),
                            records,
                        );
                        emit_native_capture_exit(
                            &mut builder,
                            continuation_codegen,
                            ip,
                            block_instruction_offsets[ip],
                            &local_tags,
                            &instruction_stack,
                            &stack_tags,
                        );
                        continue;
                    }
                    Op::MapSet => {
                        let input_types = stack_types[ip]
                            .as_ref()
                            .ok_or_else(|| "missing map set input types".to_owned())?;
                        let argument_start = input_types
                            .len()
                            .checked_sub(3)
                            .ok_or_else(|| "map set stack underflow".to_owned())?;
                        let map_type = input_types[argument_start].clone();
                        let key_type = input_types[argument_start + 1].clone();
                        let value_type = input_types[argument_start + 2].clone();
                        let value = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        let key = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        let map = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        let result_type = stack_types
                            .get(ip + 1)
                            .and_then(Option::as_ref)
                            .and_then(|types| types.last())
                            .ok_or_else(|| "missing map set result type".to_owned())?;

                        // The local the result goes to lets go of what it held first, and the
                        // map this one is put back in is looked at apart.
                        let stored = match function.code.get(ip + 1).map(|next| &next.op) {
                            Some(Op::Store(slot)) => Some(*slot),
                            _ => None,
                        };
                        let below = &input_types[..argument_start];
                        let parent = nested_map_parent(function, ip).filter(|parent| {
                            Some(parent.slot) != stored
                                && matches!(&held_types[parent.slot],
                                    Some(Type::Map(item)) if **item == map_type)
                        });
                        let (parent_map, parent_key, names) = match &parent {
                            None => {
                                let none = builder.ins().iconst(types::I64, 0);
                                (none, none, stack.len())
                            }
                            Some(parent) => {
                                let outer = builder.use_var(local_vars[parent.slot]);
                                match parent.key {
                                    ParentKey::Local(slot) => {
                                        (outer, builder.use_var(local_vars[slot]), stack.len())
                                    }
                                    ParentKey::Constant(at) => {
                                        let handle = self
                                            .constant_handles
                                            .get(index)
                                            .and_then(|handles| handles.get(at))
                                            .copied()
                                            .flatten()
                                            .ok_or_else(|| {
                                                "native constant handle is missing".to_owned()
                                            })?;
                                        (
                                            outer,
                                            builder.ins().iconst(types::I64, handle),
                                            stack.len(),
                                        )
                                    }
                                    ParentKey::Stacked => {
                                        let start = stack
                                            .len()
                                            .checked_sub(2)
                                            .ok_or_else(|| "stack underflow".to_owned())?;
                                        // The map the result goes to is the one that is held.
                                        let same =
                                            builder.ins().icmp(IntCC::Equal, stack[start], outer);
                                        let none = builder.ins().iconst(types::I64, 0);
                                        let outer = builder.ins().select(same, outer, none);
                                        (outer, stack[start + 1], start)
                                    }
                                }
                            }
                        };
                        // `return map_set(..)`: the function's names for the map are let go
                        // first, as the interpreter does.
                        let returned = matches!(
                            function.code.get(ip + 1).map(|next| &next.op),
                            Some(Op::Return)
                        );
                        let mut held = Vec::new();
                        let mut unseen =
                            if constants_contain_value(all_functions, &map_type, records) {
                                crate::VALUE_MAY_BE_CONSTANT
                            } else {
                                0
                            };
                        for (local, ty) in held_types.iter().enumerate() {
                            let Some(ty) = ty else { continue };
                            if matches!(ty, Type::Fn(_, _)) {
                                unseen |= crate::VALUE_MAY_BE_HELD;
                            }
                            if Some(local) != stored
                                && parent.as_ref().is_none_or(|parent| parent.slot != local)
                                && !(returned && *ty == map_type)
                            {
                                held.push((ty, builder.use_var(local_vars[local])));
                            }
                        }
                        held.extend(below.iter().zip(stack.iter().copied()).take(names));
                        held.push((&value_type, value));
                        let holds = collection_helper(
                            &mut self.module,
                            builder.func,
                            emit_rows::HOLDS_VALUE,
                        );
                        let mut found = emit_rows::emit_value_holders(
                            &mut builder,
                            holds,
                            arena_pointer,
                            map,
                            &map_type,
                            &held,
                            records,
                        );
                        if let (Some(parent), Some(parent_type)) = (
                            &parent,
                            parent
                                .as_ref()
                                .and_then(|parent| held_types[parent.slot].as_ref()),
                        ) {
                            if let ParentKey::Stacked = parent.key {
                                // Where the two are not one map, the one on the stack holds what
                                // it holds as anything else does.
                                let start = names;
                                let is_other =
                                    builder.ins().icmp_imm_s(IntCC::Equal, parent_map, 0);
                                let zero = builder.ins().iconst(types::I64, 0);
                                let other = builder.ins().select(is_other, stack[start], zero);
                                let own = builder.use_var(local_vars[parent.slot]);
                                let own = builder.ins().select(is_other, own, zero);
                                let more = emit_rows::emit_value_holders(
                                    &mut builder,
                                    holds,
                                    arena_pointer,
                                    map,
                                    &map_type,
                                    &[(parent_type, other), (parent_type, own)],
                                    records,
                                );
                                found = builder.ins().bor(found, more);
                            }
                            let outer = emit_rows::emit_value_holders(
                                &mut builder,
                                holds,
                                arena_pointer,
                                parent_map,
                                parent_type,
                                &held,
                                records,
                            );
                            let outer = builder.ins().ishl_imm_s(outer, 2);
                            found = builder.ins().bor(found, outer);
                        }
                        if unseen != 0 {
                            found = builder.ins().bor_imm_s(found, unseen);
                        }
                        let arguments = [map, key, value, found, parent_map, parent_key];
                        let argument_types = [
                            map_type.clone(),
                            key_type,
                            value_type.clone(),
                            Type::Int,
                            map_type,
                            Type::Text,
                        ];
                        let local_tags =
                            continuation_local_tags(function, &type_states, ip, records);
                        let stack_tags = continuation_stack_tags(
                            &type_states,
                            ip,
                            instruction_stack.len(),
                            records,
                        );
                        let operation_index = native_direct_operation_index(&instruction.op)
                            .ok_or_else(|| "missing native map set operation".to_owned())?;
                        let mut argument_tag_overrides = vec![None; arguments.len()];
                        if matches!(value_type, Type::List(_)) {
                            argument_tag_overrides[2] = Some(native_list_bridge_tag(&value_type));
                        }
                        if let Type::Record(name) = &value_type {
                            if let Some(record_index) = records.iter().position(|record| {
                                record.name == *name
                                    && native_record_has_native_layout(record, records)
                            }) {
                                argument_tag_overrides[2] = Some(
                                    native_record_bridge_tag(record_index)
                                        .ok_or_else(|| "native record tag overflow".to_owned())?,
                                );
                            }
                        }
                        let result = emit_native_direct_operation_call_with_argument_tag_overrides(
                            &mut builder,
                            ptr,
                            direct_operations[operation_index],
                            continuation_codegen,
                            ip,
                            block_instruction_offsets[ip],
                            &arguments,
                            &argument_types,
                            &argument_tag_overrides,
                            result_type,
                            &local_tags,
                            &instruction_stack,
                            &stack_tags,
                        )?;
                        stack.push(result);
                    }
                    Op::CollectionLocal(function, slot) if *function == paths::READ_RECORD => {
                        let list_index = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        let list = builder.use_var(local_vars[*slot]);
                        let inside = emit_rows::within(&mut builder, list, list_index);
                        let read = builder.create_block();
                        let exit_args = step_exit_args(
                            &mut builder,
                            steps_var,
                            ip,
                            block_instruction_offsets[ip] + 1,
                        );
                        builder.ins().brif(inside, read, &[], fallback, &exit_args);
                        builder.switch_to_block(read);
                        builder.seal_block(read);
                        let address = emit_rows::item_address(&mut builder, list, list_index);
                        stack.push(
                            builder
                                .ins()
                                .load(types::I64, MemFlagsData::new(), address, 0),
                        );
                    }
                    Op::CollectionLocal(CollectionFunction::TakeItem, slot) => {
                        let list_index = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        let outer = builder.use_var(local_vars[*slot]);
                        let outer_type = held_types[*slot]
                            .clone()
                            .ok_or_else(|| "missing list local type".to_owned())?;
                        let Type::List(row_type) = &outer_type else {
                            return Err("a row is taken out of something else".to_owned());
                        };
                        let taken = match function.code.get(ip + 1).map(|next| &next.op) {
                            Some(Op::Store(taken)) => *taken,
                            _ => return Err("a row is not taken into a local".to_owned()),
                        };
                        let mut outers = Vec::new();
                        let mut rows = Vec::new();
                        let planes = planes_of(&mut builder, &held_types, &local_vars, &outer_type);
                        for (other, ty) in held_types.iter().enumerate() {
                            if other != *slot && ty.as_ref() == Some(&outer_type) {
                                outers.push(builder.use_var(local_vars[other]));
                            } else if other != taken && ty.as_ref() == Some(&**row_type) {
                                rows.push(builder.use_var(local_vars[other]));
                            }
                        }
                        let helper =
                            collection_helper(&mut self.module, builder.func, emit_rows::TAKE_ROW);
                        let (row, outer) = emit_rows::emit_take_row(
                            &mut builder,
                            helper,
                            arena_pointer,
                            outer,
                            list_index,
                            [&outers, &planes, &rows],
                        );
                        emit_or_fallback(
                            &mut builder,
                            row,
                            steps_var,
                            ip,
                            block_instruction_offsets[ip] + 1,
                            fallback,
                        );
                        builder.def_var(local_vars[*slot], outer);
                        stack.push(row);
                    }
                    Op::ListSetLocal(slot)
                        if takes_rows
                            && held_types[*slot].as_ref().is_some_and(collections::is_rows) =>
                    {
                        let row = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        let list_index = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        let outer = builder.use_var(local_vars[*slot]);
                        let outers: Vec<_> = held_types
                            .iter()
                            .enumerate()
                            .filter(|(other, ty)| other != slot && **ty == held_types[*slot])
                            .map(|(other, _)| builder.use_var(local_vars[other]))
                            .collect();
                        let planes = held_types[*slot]
                            .as_ref()
                            .map(|ty| planes_of(&mut builder, &held_types, &local_vars, ty))
                            .unwrap_or_default();
                        let helper =
                            collection_helper(&mut self.module, builder.func, emit_rows::PUT_ROW);
                        let updated = emit_rows::emit_put_row(
                            &mut builder,
                            helper,
                            arena_pointer,
                            outer,
                            list_index,
                            row,
                            [&outers, &planes],
                        );
                        emit_or_fallback(
                            &mut builder,
                            updated,
                            steps_var,
                            ip,
                            block_instruction_offsets[ip] + 1,
                            fallback,
                        );
                        builder.def_var(local_vars[*slot], updated);
                    }
                    // A row taken out of a list, whose holders were found as it was taken, or a
                    // list with another name: the names in the function are compared here.
                    Op::ListSetLocal(slot) | Op::ListPushLocal(slot) if compared_lists[*slot] => {
                        if named_rows[*slot] {
                            let known = emit_named_row(
                                &mut self.module,
                                &mut builder,
                                arena_pointer,
                                &held_types,
                                &local_vars,
                                &row_places,
                                *slot,
                                &mut collection_helper,
                            );
                            emit_or_fallback(
                                &mut builder,
                                known,
                                steps_var,
                                ip,
                                block_instruction_offsets[ip] + 1,
                                fallback,
                            );
                        }
                        let value = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        let row = builder.use_var(local_vars[*slot]);
                        let kind = match &held_types[*slot] {
                            Some(Type::List(item)) => native_kept_list_kind(item, records),
                            _ => None,
                        }
                        .ok_or_else(|| "unsupported native row".to_owned())?;
                        let rows: Vec<_> = held_types
                            .iter()
                            .enumerate()
                            .filter(|(other, ty)| other != slot && **ty == held_types[*slot])
                            .map(|(other, _)| builder.use_var(local_vars[other]))
                            .collect();
                        let updated = if matches!(instruction.op, Op::ListSetLocal(_)) {
                            let list_index =
                                stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                            let helper = collection_helper(
                                &mut self.module,
                                builder.func,
                                emit_rows::LIST_SET_HELD,
                            );
                            emit_rows::emit_set_row_item(
                                &mut builder,
                                helper,
                                arena_pointer,
                                row,
                                list_index,
                                value,
                                kind,
                                &rows,
                                self.count_guest_branch.is_some(),
                            )
                        } else {
                            let helper = collection_helper(
                                &mut self.module,
                                builder.func,
                                emit_rows::LIST_PUSH_HELD,
                            );
                            let held = emit_rows::emit_held(&mut builder, row, &rows);
                            let kind = builder.ins().iconst(types::I64, kind);
                            let call = builder
                                .ins()
                                .call(helper, &[arena_pointer, row, value, kind, held]);
                            builder.inst_results(call)[0]
                        };
                        emit_or_fallback(
                            &mut builder,
                            updated,
                            steps_var,
                            ip,
                            block_instruction_offsets[ip] + 1,
                            fallback,
                        );
                        builder.def_var(local_vars[*slot], updated);
                    }
                    Op::Collection(
                        changed @ (CollectionFunction::ListInsert | CollectionFunction::ListRemove),
                    )
                    | Op::CollectionLocal(
                        changed @ (CollectionFunction::ListInsert | CollectionFunction::ListRemove),
                        _,
                    ) => {
                        let insert = *changed == CollectionFunction::ListInsert;
                        let local = match instruction.op {
                            Op::CollectionLocal(_, slot) => Some(slot),
                            _ => None,
                        };
                        if let Some(slot) = local.filter(|slot| named_rows[*slot]) {
                            let known = emit_named_row(
                                &mut self.module,
                                &mut builder,
                                arena_pointer,
                                &held_types,
                                &local_vars,
                                &row_places,
                                slot,
                                &mut collection_helper,
                            );
                            emit_or_fallback(
                                &mut builder,
                                known,
                                steps_var,
                                ip,
                                block_instruction_offsets[ip] + 1,
                                fallback,
                            );
                        }
                        let value = if insert {
                            Some(stack.pop().ok_or_else(|| "stack underflow".to_owned())?)
                        } else {
                            None
                        };
                        let list_index = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        let (list, item_type, held) = match local {
                            Some(slot) => {
                                let list = builder.use_var(local_vars[slot]);
                                let list_type = held_types[slot].clone();
                                let mut others = Vec::new();
                                if compared_lists[slot]
                                    || !list_local_is_exclusive_in(function, all_functions, slot)
                                {
                                    for (other, ty) in held_types.iter().enumerate() {
                                        if other != slot && *ty == list_type {
                                            others.push(builder.use_var(local_vars[other]));
                                        }
                                    }
                                    let below = stack_types[ip]
                                        .as_ref()
                                        .ok_or_else(|| "missing stack types".to_owned())?;
                                    for (value, ty) in stack.iter().zip(below.iter()) {
                                        if Some(ty) == list_type.as_ref() {
                                            others.push(*value);
                                        }
                                    }
                                }
                                let held = emit_rows::emit_held(&mut builder, list, &others);
                                (list, list_type, held)
                            }
                            None => {
                                let list =
                                    stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                                let held =
                                    collections::collection_operand(function, all_functions, ip)
                                        != Some(collections::Operand::Fresh);
                                let held = builder.ins().iconst(types::I64, i64::from(held));
                                let list_type = stack_types[ip]
                                    .as_ref()
                                    .and_then(|types| types.get(stack.len()))
                                    .cloned();
                                (list, list_type, held)
                            }
                        };
                        let kind = match &item_type {
                            Some(Type::List(item)) => native_kept_list_kind(item, records),
                            _ => None,
                        }
                        .ok_or_else(|| "unsupported native list item".to_owned())?;
                        let kind = builder.ins().iconst(types::I64, kind);
                        let helper = collection_helper(
                            &mut self.module,
                            builder.func,
                            if insert {
                                emit_rows::LIST_INSERT
                            } else {
                                emit_rows::LIST_REMOVE
                            },
                        );
                        let call = match value {
                            Some(value) => builder.ins().call(
                                helper,
                                &[arena_pointer, list, list_index, value, kind, held],
                            ),
                            None => builder
                                .ins()
                                .call(helper, &[arena_pointer, list, list_index, kind, held]),
                        };
                        let updated = builder.inst_results(call)[0];
                        emit_or_fallback(
                            &mut builder,
                            updated,
                            steps_var,
                            ip,
                            block_instruction_offsets[ip] + 1,
                            fallback,
                        );
                        match local {
                            Some(slot) => builder.def_var(local_vars[slot], updated),
                            None => stack.push(updated),
                        }
                    }
                    // An update inside the map: the key is one of its steps.
                    Op::CollectionLocal(_, slot)
                        if self
                            .path_updates
                            .get(index)
                            .is_some_and(|updates| updates.contains_key(&ip)) =>
                    {
                        stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        let update = self.path_updates[index][&ip].clone();
                        let locals = type_states.locals_at_ip[ip]
                            .as_ref()
                            .ok_or_else(|| "missing local types".to_owned())?;
                        let local_type = |slot: usize| {
                            locals
                                .get(slot)
                                .cloned()
                                .flatten()
                                .ok_or_else(|| "missing path operand type".to_owned())
                        };
                        let root_type = local_type(*slot)?;
                        let below = stack_types[ip]
                            .as_ref()
                            .ok_or_else(|| "missing stack types".to_owned())?;
                        let mut holders = Vec::new();
                        let mut unseen = 0;
                        for (other, ty) in held_types.iter().enumerate() {
                            let Some(ty) = ty else { continue };
                            if matches!(ty, Type::Fn(_, _)) {
                                unseen |= crate::VALUE_MAY_BE_HELD;
                            }
                            if other != *slot {
                                holders.push((ty.clone(), builder.use_var(local_vars[other])));
                            }
                        }
                        holders.extend(below.iter().cloned().zip(stack.iter().copied()));
                        let mut inside = Vec::new();
                        paths::held_types_inside(&root_type, records, &mut inside);
                        if inside
                            .iter()
                            .any(|ty| constants_contain_value(all_functions, ty, records))
                        {
                            unseen |= crate::VALUE_MAY_BE_CONSTANT;
                        }
                        holders.retain(|(ty, _)| {
                            paths::holds_interpreter_values(ty, records)
                                && inside
                                    .iter()
                                    .any(|held| held == ty || may_contain_value(ty, held, records))
                        });
                        // Those that can hold the map itself come first.
                        let (mut names, others): (Vec<_>, Vec<_>) =
                            holders.into_iter().partition(|(ty, _)| {
                                *ty == root_type || may_contain_value(ty, &root_type, records)
                            });
                        let roots = names.len();
                        names.extend(others);
                        let operands = update.locals();
                        let types = operands
                            .iter()
                            .map(|slot| local_type(*slot))
                            .collect::<Result<Vec<_>, _>>()?;
                        let plan = crate::PathPlan::new(
                            &update,
                            &root_type,
                            &types,
                            roots,
                            unseen,
                            instruction.span,
                            records,
                        )
                        .ok_or_else(|| "unsupported update inside a map".to_owned())?;
                        let mut words: Vec<_> = operands
                            .iter()
                            .map(|slot| builder.use_var(local_vars[*slot]))
                            .collect();
                        words.extend(names.into_iter().map(|(_, name)| name));
                        let root = builder.use_var(local_vars[*slot]);
                        let helper = collection_helper(
                            &mut self.module,
                            builder.func,
                            emit_rows::UPDATE_PATH,
                        );
                        let updated = emit_rows::emit_update_path(
                            &mut builder,
                            helper,
                            arena_pointer,
                            &plan,
                            root,
                            &words,
                        );
                        self.path_plans.push(plan);
                        emit_or_fallback(
                            &mut builder,
                            updated,
                            steps_var,
                            ip,
                            block_instruction_offsets[ip] + 1,
                            fallback,
                        );
                        builder.def_var(local_vars[*slot], updated);
                    }
                    Op::Collection(changed) | Op::CollectionLocal(changed, _) => {
                        // A map or a set, which the arena holds as the interpreter's value.
                        let local = match instruction.op {
                            Op::CollectionLocal(_, slot) => Some(slot),
                            _ => None,
                        };
                        let input_types = stack_types[ip]
                            .as_ref()
                            .ok_or_else(|| "missing collection operand types".to_owned())?;
                        let popped = changed.arity() - usize::from(local.is_some());
                        let start = stack
                            .len()
                            .checked_sub(popped)
                            .ok_or_else(|| "stack underflow".to_owned())?;
                        let mut arguments = stack.split_off(start);
                        let mut argument_types = input_types[start..].to_vec();
                        if let Some(slot) = local {
                            let ty = held_types[slot]
                                .clone()
                                .ok_or_else(|| "missing collection local type".to_owned())?;
                            arguments.insert(0, builder.use_var(local_vars[slot]));
                            argument_types.insert(0, ty);
                        }
                        let result_type =
                            collections::collection_type(*changed, &argument_types, records)
                                .ok_or_else(|| "unsupported collection operands".to_owned())?;
                        if changed.updates_local() {
                            let target = arguments[0];
                            let mut held = Vec::new();
                            let mut unseen = if constants_contain_value(
                                all_functions,
                                &argument_types[0],
                                records,
                            ) {
                                crate::VALUE_MAY_BE_CONSTANT
                            } else {
                                0
                            };
                            for (other, ty) in held_types.iter().enumerate() {
                                let Some(ty) = ty else { continue };
                                if matches!(ty, Type::Fn(_, _)) {
                                    unseen |= crate::VALUE_MAY_BE_HELD;
                                }
                                if Some(other) != local {
                                    held.push((ty, builder.use_var(local_vars[other])));
                                }
                            }
                            held.extend(input_types.iter().zip(stack.iter().copied()));
                            held.extend(
                                argument_types[1..]
                                    .iter()
                                    .zip(arguments[1..].iter().copied()),
                            );
                            let holds = collection_helper(
                                &mut self.module,
                                builder.func,
                                emit_rows::HOLDS_VALUE,
                            );
                            let mut found = emit_rows::emit_value_holders(
                                &mut builder,
                                holds,
                                arena_pointer,
                                target,
                                &argument_types[0],
                                &held,
                                records,
                            );
                            if unseen != 0 {
                                found = builder.ins().bor_imm_s(found, unseen);
                            }
                            arguments.push(found);
                            argument_types.push(Type::Int);
                        } else if *changed != CollectionFunction::SetFromList {
                            // Which kind of list the runtime makes of the values.
                            arguments.push(
                                builder
                                    .ins()
                                    .iconst(types::I64, crate::intern_type(&result_type)),
                            );
                            argument_types.push(Type::Int);
                        }
                        let operation_index = native_direct_operation_index(&instruction.op)
                            .ok_or_else(|| "missing native collection operation".to_owned())?;
                        let local_tags =
                            continuation_local_tags(function, &type_states, ip, records);
                        let stack_tags = continuation_stack_tags(
                            &type_states,
                            ip,
                            instruction_stack.len(),
                            records,
                        );
                        let updated = emit_native_direct_operation_call(
                            &mut builder,
                            ptr,
                            direct_operations[operation_index],
                            continuation_codegen,
                            ip,
                            block_instruction_offsets[ip],
                            &arguments,
                            &argument_types,
                            &result_type,
                            &local_tags,
                            &instruction_stack,
                            &stack_tags,
                        )?;
                        match local {
                            Some(slot) => builder.def_var(local_vars[slot], updated),
                            None => stack.push(updated),
                        }
                    }
                    // A list of numbers or `Bool` that another name may hold: decided at run
                    // time as a counted push is, from the list's `owned` mark and the function's
                    // other names of it.
                    Op::ListSetLocal(slot)
                        if stack_types[ip]
                            .as_ref()
                            .and_then(|types| types.last())
                            .is_some_and(|ty| {
                                matches!(ty, Type::Int | Type::Bool | Type::Float64)
                            })
                            && counted_list_set_local(function, all_functions, *slot) =>
                    {
                        let value = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        let list_index = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        let list_handle = builder.use_var(local_vars[*slot]);
                        let locals = type_states
                            .locals_at_ip
                            .get(ip)
                            .and_then(Option::as_ref)
                            .ok_or_else(|| "missing local types".to_owned())?;
                        let list_type = locals
                            .get(*slot)
                            .cloned()
                            .flatten()
                            .ok_or_else(|| "missing list local type".to_owned())?;
                        let kind = match &list_type {
                            Type::List(item) => native_list_kind(item)
                                .ok_or_else(|| "unsupported native list item".to_owned())?,
                            _ => return Err("counted update of an unsupported list".to_owned()),
                        };
                        let type_stack = stack_types[ip]
                            .as_ref()
                            .ok_or_else(|| "missing list update types".to_owned())?;
                        let mut held = builder.ins().iconst(types::I64, 0);
                        for (other, ty) in locals.iter().enumerate() {
                            if other != *slot && ty.as_ref() == Some(&list_type) {
                                let holder = builder.use_var(local_vars[other]);
                                let same = builder.ins().icmp(IntCC::Equal, holder, list_handle);
                                let same = builder.ins().uextend(types::I64, same);
                                held = builder.ins().bor(held, same);
                            }
                        }
                        for (below, ty) in stack.iter().zip(type_stack.iter()) {
                            if *ty == list_type {
                                let same = builder.ins().icmp(IntCC::Equal, *below, list_handle);
                                let same = builder.ins().uextend(types::I64, same);
                                held = builder.ins().bor(held, same);
                            }
                        }
                        let kind_value = builder.ins().iconst(types::I64, kind);
                        let result = builder.ins().call(
                            list_set_value,
                            &[
                                arena_pointer,
                                list_handle,
                                list_index,
                                value,
                                kind_value,
                                held,
                            ],
                        );
                        let updated = builder.inst_results(result)[0];
                        emit_or_fallback(
                            &mut builder,
                            updated,
                            steps_var,
                            ip,
                            block_instruction_offsets[ip] + 1,
                            fallback,
                        );
                        builder.def_var(local_vars[*slot], updated);
                    }
                    // A list of texts or records nothing else in the function holds.
                    Op::ListSetLocal(slot)
                        if stack_types[ip]
                            .as_ref()
                            .and_then(|types| types.last())
                            .is_some_and(|ty| matches!(ty, Type::Text | Type::Record(_))) =>
                    {
                        let value = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        let list_index = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        let list = builder.use_var(local_vars[*slot]);
                        let kind = stack_types[ip]
                            .as_ref()
                            .and_then(|types| types.last())
                            .and_then(|item| native_kept_list_kind(item, records))
                            .ok_or_else(|| "unsupported native list item".to_owned())?;
                        // A list of texts that another name may hold: its other names here are
                        // compared with it, and its `owned` mark says the rest
                        // (`counted_list_set_local`).
                        let mut holders = Vec::new();
                        if counted_list_set_local(function, all_functions, *slot) {
                            let locals = type_states
                                .locals_at_ip
                                .get(ip)
                                .and_then(Option::as_ref)
                                .ok_or_else(|| "missing local types".to_owned())?;
                            let list_type = locals
                                .get(*slot)
                                .cloned()
                                .flatten()
                                .ok_or_else(|| "missing list local type".to_owned())?;
                            for (other, ty) in locals.iter().enumerate() {
                                if other != *slot && ty.as_ref() == Some(&list_type) {
                                    holders.push(builder.use_var(local_vars[other]));
                                }
                            }
                            let type_stack = stack_types[ip]
                                .as_ref()
                                .ok_or_else(|| "missing list update types".to_owned())?;
                            for (below, ty) in stack.iter().zip(type_stack.iter()) {
                                if *ty == list_type {
                                    holders.push(*below);
                                }
                            }
                        }
                        let helper = collection_helper(
                            &mut self.module,
                            builder.func,
                            emit_rows::LIST_SET_HELD,
                        );
                        let updated = emit_rows::emit_set_row_item(
                            &mut builder,
                            helper,
                            arena_pointer,
                            list,
                            list_index,
                            value,
                            kind,
                            &holders,
                            self.count_guest_branch.is_some(),
                        );
                        emit_or_fallback(
                            &mut builder,
                            updated,
                            steps_var,
                            ip,
                            block_instruction_offsets[ip] + 1,
                            fallback,
                        );
                        builder.def_var(local_vars[*slot], updated);
                    }
                    Op::ListSetLocal(slot) => {
                        let value = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        let list_index = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        let list_handle = builder.use_var(local_vars[*slot]);
                        let item_type = stack_types[ip]
                            .as_ref()
                            .and_then(|types| types.last())
                            .ok_or_else(|| "missing list update item type".to_owned())?;
                        let list_set =
                            native_list_set_function(item_type, false, list_set_functions)
                                .ok_or_else(|| "unsupported native list item".to_owned())?;
                        let result = builder
                            .ins()
                            .call(list_set, &[arena_pointer, list_handle, list_index, value]);
                        let updated = builder.inst_results(result)[0];
                        let null = builder.ins().iconst(ptr, 0);
                        let succeeded = builder.ins().icmp(IntCC::NotEqual, updated, null);
                        let success = builder.create_block();
                        let exit_args = step_exit_args(
                            &mut builder,
                            steps_var,
                            ip,
                            block_instruction_offsets[ip] + 1,
                        );
                        builder
                            .ins()
                            .brif(succeeded, success, &[], fallback, &exit_args);
                        builder.switch_to_block(success);
                        builder.def_var(local_vars[*slot], updated);
                        builder.seal_block(success);
                    }
                    Op::ListPushLocal(slot)
                        if !list_local_is_exclusive_in(function, all_functions, *slot) =>
                    {
                        // A push whose list may have another holder: decided at run time
                        // (`counted_list_push_local`) from the list's `owned` mark and the
                        // function's other names of it, its locals and what is on the stack.
                        let value = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        let list_handle = builder.use_var(local_vars[*slot]);
                        let locals = type_states
                            .locals_at_ip
                            .get(ip)
                            .and_then(Option::as_ref)
                            .ok_or_else(|| "missing local types".to_owned())?;
                        let list_type = locals
                            .get(*slot)
                            .cloned()
                            .flatten()
                            .ok_or_else(|| "missing list local type".to_owned())?;
                        let kind = match &list_type {
                            Type::List(item) if counted_list_item(item) => {
                                native_list_kind(item)
                                    .ok_or_else(|| "unsupported native list item".to_owned())?
                            }
                            _ => return Err("counted push on an unsupported list".to_owned()),
                        };
                        let type_stack = stack_types[ip]
                            .as_ref()
                            .ok_or_else(|| "missing list push types".to_owned())?;
                        let mut holders = Vec::new();
                        for (other, ty) in locals.iter().enumerate() {
                            if other != *slot && ty.as_ref() == Some(&list_type) {
                                holders.push(builder.use_var(local_vars[other]));
                            }
                        }
                        for (below, ty) in stack.iter().zip(type_stack.iter()) {
                            if *ty == list_type {
                                holders.push(*below);
                            }
                        }
                        let mut held = builder.ins().iconst(types::I64, 0);
                        for holder in holders {
                            let same = builder.ins().icmp(IntCC::Equal, holder, list_handle);
                            let same = builder.ins().uextend(types::I64, same);
                            held = builder.ins().bor(held, same);
                        }
                        let kind_value = builder.ins().iconst(types::I64, kind);
                        let result = builder.ins().call(
                            list_push_local_counted,
                            &[arena_pointer, list_handle, value, kind_value, held],
                        );
                        let updated = builder.inst_results(result)[0];
                        let zero = builder.ins().iconst(types::I64, 0);
                        let succeeded = builder.ins().icmp(IntCC::NotEqual, updated, zero);
                        let success = builder.create_block();
                        let exit_args = step_exit_args(
                            &mut builder,
                            steps_var,
                            ip,
                            block_instruction_offsets[ip] + 1,
                        );
                        builder
                            .ins()
                            .brif(succeeded, success, &[], fallback, &exit_args);
                        builder.switch_to_block(success);
                        builder.def_var(local_vars[*slot], updated);
                        builder.seal_block(success);
                    }
                    Op::ListPushLocal(slot) => {
                        let value = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        let list_handle = builder.use_var(local_vars[*slot]);
                        let item_type = stack_types[ip]
                            .as_ref()
                            .and_then(|types| types.last())
                            .ok_or_else(|| "missing list push item type".to_owned())?;
                        let kind = match layout_record_index(item_type, records) {
                            // 5 and up: a record of scalars, copied into the arena by the push.
                            Some(record_index) => i64::try_from(record_index)
                                .map_err(|_| "record index overflow".to_owned())?
                                .saturating_add(5),
                            None => native_list_kind(item_type)
                                .ok_or_else(|| "unsupported native list item".to_owned())?,
                        };
                        let kind_value = builder.ins().iconst(types::I64, kind);
                        let result = builder
                            .ins()
                            .call(list_push, &[arena_pointer, list_handle, value, kind_value]);
                        let pushed = builder.inst_results(result)[0];
                        let zero = builder.ins().iconst(types::I64, 0);
                        let succeeded = builder.ins().icmp(IntCC::NotEqual, pushed, zero);
                        let success = builder.create_block();
                        let exit_args = step_exit_args(
                            &mut builder,
                            steps_var,
                            ip,
                            block_instruction_offsets[ip] + 1,
                        );
                        builder
                            .ins()
                            .brif(succeeded, success, &[], fallback, &exit_args);
                        builder.switch_to_block(success);
                        // A list something else holds too, such as a constant, is copied first.
                        builder.def_var(local_vars[*slot], pushed);
                        builder.seal_block(success);
                    }
                    Op::ListPush | Op::ListSet => {
                        // `list_push(xs, v)` and `list_set(xs, i, v)` that hand back a list.
                        let set = matches!(instruction.op, Op::ListSet);
                        let operands = if set { 3 } else { 2 };
                        let type_stack = stack_types[ip]
                            .as_ref()
                            .ok_or_else(|| "missing list update types".to_owned())?;
                        let list_type = type_stack
                            .len()
                            .checked_sub(operands)
                            .and_then(|at| type_stack.get(at))
                            .cloned()
                            .ok_or_else(|| "stack underflow".to_owned())?;
                        let Type::List(item_type) = &list_type else {
                            return Err("list update on a value that is not a list".to_owned());
                        };
                        let kind = if !set && copied_handle_item(item_type, records) {
                            NATIVE_LIST_COPIED_HANDLE_KIND
                        } else {
                            native_list_kind(item_type)
                                .ok_or_else(|| "unsupported native list item".to_owned())?
                        };
                        let value = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        let list_index = if set {
                            Some(stack.pop().ok_or_else(|| "stack underflow".to_owned())?)
                        } else {
                            None
                        };
                        let list = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        // Whether the interpreter would find another holder of the list in this
                        // function: a local or a value under it on the stack. Where the update
                        // is returned the interpreter lets go of the locals first. A list whose
                        // holders cannot be followed (`owner_tracked_update`) is always copied.
                        let tracked = owner_tracked_update(function, all_functions, ip);
                        let returned = matches!(
                            function.code.get(ip + 1).map(|next| &next.op),
                            Some(Op::Return)
                        );
                        let loaded =
                            !returned && update_operand_is_loaded(function, all_functions, ip);
                        let always_copy = !tracked || loaded;
                        let typed_copy = set && always_copy;
                        let mut held = if typed_copy {
                            list
                        } else {
                            builder.ins().iconst(types::I64, i64::from(always_copy))
                        };
                        if tracked && !returned && !loaded {
                            let locals = type_states
                                .locals_at_ip
                                .get(ip)
                                .and_then(Option::as_ref)
                                .ok_or_else(|| "missing local types".to_owned())?;
                            let mut holders = Vec::new();
                            for (slot, ty) in locals.iter().enumerate() {
                                if ty.as_ref() == Some(&list_type) {
                                    holders.push(builder.use_var(local_vars[slot]));
                                }
                            }
                            for (below, ty) in stack.iter().zip(type_stack.iter()) {
                                if *ty == list_type {
                                    holders.push(*below);
                                }
                            }
                            for holder in holders {
                                let same = builder.ins().icmp(IntCC::Equal, holder, list);
                                let same = builder.ins().uextend(types::I64, same);
                                held = builder.ins().bor(held, same);
                            }
                        }
                        let result = match list_index {
                            // A list something else holds is always copied: the typed copy.
                            Some(list_index) if typed_copy => {
                                let list_set =
                                    native_list_set_function(item_type, true, list_set_functions)
                                        .ok_or_else(|| "unsupported native list item".to_owned())?;
                                builder
                                    .ins()
                                    .call(list_set, &[arena_pointer, list, list_index, value])
                            }
                            Some(list_index) => {
                                let kind_value = builder.ins().iconst(types::I64, kind);
                                builder.ins().call(
                                    list_set_value,
                                    &[arena_pointer, list, list_index, value, kind_value, held],
                                )
                            }
                            None => {
                                let kind_value = builder.ins().iconst(types::I64, kind);
                                builder.ins().call(
                                    list_push_value,
                                    &[arena_pointer, list, value, kind_value, held],
                                )
                            }
                        };
                        let updated = builder.inst_results(result)[0];
                        let zero = builder.ins().iconst(types::I64, 0);
                        let succeeded = builder.ins().icmp(IntCC::NotEqual, updated, zero);
                        let success = builder.create_block();
                        let exit_args = step_exit_args(
                            &mut builder,
                            steps_var,
                            ip,
                            block_instruction_offsets[ip] + 1,
                        );
                        builder
                            .ins()
                            .brif(succeeded, success, &[], fallback, &exit_args);
                        builder.switch_to_block(success);
                        stack.push(updated);
                        builder.seal_block(success);
                    }
                    Op::Divide => {
                        let right = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        let left = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        if stack_types[ip].as_ref().and_then(|types| types.last())
                            == Some(&Type::Float64)
                        {
                            let left = builder.ins().bitcast(types::F64, MemFlagsData::new(), left);
                            let right =
                                builder
                                    .ins()
                                    .bitcast(types::F64, MemFlagsData::new(), right);
                            let zero = builder.ins().f64const(0.0);
                            let is_zero = builder.ins().fcmp(FloatCC::Equal, right, zero);
                            let continue_division = builder.create_block();
                            let exit_args = step_exit_args(
                                &mut builder,
                                steps_var,
                                ip,
                                block_instruction_offsets[ip] + 1,
                            );
                            builder.ins().brif(
                                is_zero,
                                divide_zero,
                                &exit_args,
                                continue_division,
                                &[],
                            );
                            builder.switch_to_block(continue_division);
                            builder.seal_block(continue_division);
                            let value = builder.ins().fdiv(left, right);
                            emit_float_finite_guard(
                                &mut builder,
                                value,
                                float_nonfinite,
                                steps_var,
                                ip,
                                block_instruction_offsets[ip] + 1,
                            );
                            stack.push(builder.ins().bitcast(
                                types::I64,
                                MemFlagsData::new(),
                                value,
                            ));
                        } else {
                            let zero = builder.ins().iconst(types::I64, 0);
                            let is_zero = builder.ins().icmp(IntCC::Equal, right, zero);
                            let continue_division = builder.create_block();
                            let exit_args = step_exit_args(
                                &mut builder,
                                steps_var,
                                ip,
                                block_instruction_offsets[ip] + 1,
                            );
                            builder.ins().brif(
                                is_zero,
                                divide_zero,
                                &exit_args,
                                continue_division,
                                &[],
                            );
                            builder.switch_to_block(continue_division);
                            builder.seal_block(continue_division);
                            let needs_overflow_exit =
                                stack_types[ip].as_ref().is_some_and(|stack| {
                                    native_integer_overflow_operation_at(
                                        &instruction.op,
                                        stack,
                                        function,
                                        ip,
                                        &leader_indices,
                                    )
                                });
                            if needs_overflow_exit {
                                let min = builder.ins().iconst(types::I64, i64::MIN);
                                let minus_one = builder.ins().iconst(types::I64, -1);
                                let is_min = builder.ins().icmp(IntCC::Equal, left, min);
                                let is_minus_one =
                                    builder.ins().icmp(IntCC::Equal, right, minus_one);
                                let overflow = builder.ins().band(is_min, is_minus_one);
                                let local_tags =
                                    continuation_local_tags(function, &type_states, ip, records);
                                let stack_tags = continuation_stack_tags(
                                    &type_states,
                                    ip,
                                    instruction_stack.len(),
                                    records,
                                );
                                emit_native_overflow_side_exit(
                                    &mut builder,
                                    overflow,
                                    continuation_codegen,
                                    ip,
                                    block_instruction_offsets[ip],
                                    &local_tags,
                                    &instruction_stack,
                                    &stack_tags,
                                );
                                stack.push(builder.ins().sdiv(left, right));
                            } else {
                                stack.push(builder.ins().sdiv(left, right));
                            }
                        }
                    }
                    Op::Codec(function) if function.is_integer_bit_operation() => {
                        // Every operand and result is a machine word. Anything the word cannot
                        // answer (a count or width out of range, a result past 64 bits) replays the
                        // instruction in the VM, which gives the answer or the error.
                        let mut operands = Vec::new();
                        for _ in 0..function.arity() {
                            operands.push(stack.pop().ok_or_else(|| "stack underflow".to_owned())?);
                        }
                        operands.reverse();
                        let leave = |builder: &mut FunctionBuilder<'_>, condition| {
                            let next = builder.create_block();
                            let exit_args = step_exit_args(
                                builder,
                                steps_var,
                                ip,
                                block_instruction_offsets[ip],
                            );
                            builder
                                .ins()
                                .brif(condition, fallback, &exit_args, next, &[]);
                            builder.switch_to_block(next);
                            builder.seal_block(next);
                        };
                        let value = operands[0];
                        let result = match function {
                            guion_model::CodecFunction::IntAnd => {
                                builder.ins().band(value, operands[1])
                            }
                            guion_model::CodecFunction::IntOr => {
                                builder.ins().bor(value, operands[1])
                            }
                            guion_model::CodecFunction::IntXor => {
                                builder.ins().bxor(value, operands[1])
                            }
                            guion_model::CodecFunction::IntNot => builder.ins().bnot(value),
                            guion_model::CodecFunction::IntShiftLeft => {
                                let count = operands[1];
                                let outside = builder.ins().icmp_imm_u(
                                    IntCC::UnsignedGreaterThanOrEqual,
                                    count,
                                    64,
                                );
                                leave(&mut builder, outside);
                                let shifted = builder.ins().ishl(value, count);
                                let back = builder.ins().sshr(shifted, count);
                                let lost = builder.ins().icmp(IntCC::NotEqual, back, value);
                                leave(&mut builder, lost);
                                shifted
                            }
                            guion_model::CodecFunction::IntShiftRight => {
                                let count = operands[1];
                                let outside =
                                    builder
                                        .ins()
                                        .icmp_imm_u(IntCC::UnsignedGreaterThan, count, 64);
                                leave(&mut builder, outside);
                                let sixty_three = builder.ins().iconst(types::I64, 63);
                                let amount = builder.ins().umin(count, sixty_three);
                                builder.ins().sshr(value, amount)
                            }
                            guion_model::CodecFunction::IntBitLength => {
                                let magnitude = builder.ins().iabs(value);
                                let zeros = builder.ins().clz(magnitude);
                                let sixty_four = builder.ins().iconst(types::I64, 64);
                                builder.ins().isub(sixty_four, zeros)
                            }
                            guion_model::CodecFunction::IntBitCount => {
                                let magnitude = builder.ins().iabs(value);
                                builder.ins().popcnt(magnitude)
                            }
                            guion_model::CodecFunction::IntToUnsigned
                            | guion_model::CodecFunction::IntToSigned => {
                                let bits = operands[1];
                                let width = builder.ins().iadd_imm_s(bits, -1);
                                let outside = builder.ins().icmp_imm_u(
                                    IntCC::UnsignedGreaterThanOrEqual,
                                    width,
                                    64,
                                );
                                leave(&mut builder, outside);
                                let sixty_four = builder.ins().iconst(types::I64, 64);
                                let shift = builder.ins().isub(sixty_four, bits);
                                let high = builder.ins().ishl(value, shift);
                                if *function == guion_model::CodecFunction::IntToUnsigned {
                                    let word = builder.ins().ushr(high, shift);
                                    let wraps =
                                        builder.ins().icmp_imm_s(IntCC::SignedLessThan, word, 0);
                                    leave(&mut builder, wraps);
                                    word
                                } else {
                                    builder.ins().sshr(high, shift)
                                }
                            }
                            guion_model::CodecFunction::IntShiftRightLogical
                            | guion_model::CodecFunction::IntRotateLeft
                            | guion_model::CodecFunction::IntRotateRight => {
                                let (count, bits) = (operands[1], operands[2]);
                                let width = builder.ins().iadd_imm_s(bits, -1);
                                let bad_width = builder.ins().icmp_imm_u(
                                    IntCC::UnsignedGreaterThanOrEqual,
                                    width,
                                    64,
                                );
                                leave(&mut builder, bad_width);
                                let bad_count = builder.ins().icmp_imm_u(
                                    IntCC::UnsignedGreaterThan,
                                    count,
                                    65_536,
                                );
                                leave(&mut builder, bad_count);
                                let sixty_four = builder.ins().iconst(types::I64, 64);
                                let shift = builder.ins().isub(sixty_four, bits);
                                let all = builder.ins().iconst(types::I64, -1);
                                let mask = builder.ins().ushr(all, shift);
                                let word = builder.ins().band(value, mask);
                                let result = if *function
                                    == guion_model::CodecFunction::IntShiftRightLogical
                                {
                                    let big = builder.ins().icmp_imm_u(
                                        IntCC::UnsignedGreaterThanOrEqual,
                                        count,
                                        64,
                                    );
                                    let zero = builder.ins().iconst(types::I64, 0);
                                    let sixty_three = builder.ins().iconst(types::I64, 63);
                                    let amount = builder.ins().umin(count, sixty_three);
                                    let moved = builder.ins().ushr(word, amount);
                                    builder.ins().select(big, zero, moved)
                                } else {
                                    let reduced = builder.ins().urem(count, bits);
                                    let left =
                                        if *function == guion_model::CodecFunction::IntRotateLeft {
                                            reduced
                                        } else {
                                            let back = builder.ins().isub(bits, reduced);
                                            builder.ins().urem(back, bits)
                                        };
                                    let up = builder.ins().ishl(word, left);
                                    let down_by = builder.ins().isub(bits, left);
                                    let down = builder.ins().ushr(word, down_by);
                                    let joined = builder.ins().bor(up, down);
                                    builder.ins().band(joined, mask)
                                };
                                let wraps =
                                    builder.ins().icmp_imm_s(IntCC::SignedLessThan, result, 0);
                                leave(&mut builder, wraps);
                                result
                            }
                            _ => return Err("not an integer bit operation".to_owned()),
                        };
                        stack.push(result);
                    }
                    Op::IntToFloat => {
                        let value = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        let converted = builder.ins().fcvt_from_sint(types::F64, value);
                        stack.push(builder.ins().bitcast(
                            types::I64,
                            MemFlagsData::new(),
                            converted,
                        ));
                    }
                    // The generator state is a signed 64-bit bit pattern, so the register already
                    // holds its low 64 bits and wrapping arithmetic matches the VM exactly.
                    Op::RandomSeed => {}
                    Op::RandomAdvance => {
                        let value = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        stack.push(
                            builder
                                .ins()
                                .iadd_imm_s(value, 0x9E37_79B9_7F4A_7C15_u64 as i64),
                        );
                    }
                    Op::RandomBits => {
                        let value = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        stack.push(emit_splitmix64_mix(&mut builder, value));
                    }
                    Op::RandomUnitFloat => {
                        let value = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        let bits = emit_splitmix64_mix(&mut builder, value);
                        let top = builder.ins().ushr_imm_u(bits, 11);
                        let whole = builder.ins().fcvt_from_uint(types::F64, top);
                        let scale = builder.ins().f64const(1.0 / 9_007_199_254_740_992.0);
                        let fraction = builder.ins().fmul(whole, scale);
                        stack.push(builder.ins().bitcast(
                            types::I64,
                            MemFlagsData::new(),
                            fraction,
                        ));
                    }
                    Op::RandomBelow => {
                        let span = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        let value = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        // A span below one is an error; the VM replays it to raise exactly that.
                        let invalid = builder.ins().icmp_imm_s(IntCC::SignedLessThan, span, 1);
                        let draw = builder.create_block();
                        let exit_args = step_exit_args(
                            &mut builder,
                            steps_var,
                            ip,
                            block_instruction_offsets[ip],
                        );
                        builder.ins().brif(invalid, fallback, &exit_args, draw, &[]);
                        builder.switch_to_block(draw);
                        builder.seal_block(draw);
                        let bits = emit_splitmix64_mix(&mut builder, value);
                        // Reject outputs at or above 2^64 - (2^64 mod span), as the VM does.
                        let all_ones = builder.ins().iconst(types::I64, -1);
                        let below_max = builder.ins().urem(all_ones, span);
                        let next = builder.ins().iadd_imm_s(below_max, 1);
                        let tail = builder.ins().urem(next, span);
                        let limit = builder.ins().bnot(tail);
                        let accept =
                            builder
                                .ins()
                                .icmp(IntCC::UnsignedLessThanOrEqual, bits, limit);
                        let reduced = builder.ins().urem(bits, span);
                        let rejected = builder.ins().iconst(types::I64, -1);
                        stack.push(builder.ins().select(accept, reduced, rejected));
                    }
                    Op::FloatToInt => {
                        // Beyond this bound the result is a big integer, which the VM builds.
                        let value = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        let value = builder
                            .ins()
                            .bitcast(types::F64, MemFlagsData::new(), value);
                        let magnitude = builder.ins().fabs(value);
                        let bound = builder.ins().f64const(9.0e18);
                        let too_large =
                            builder
                                .ins()
                                .fcmp(FloatCC::GreaterThanOrEqual, magnitude, bound);
                        let convert = builder.create_block();
                        let exit_args = step_exit_args(
                            &mut builder,
                            steps_var,
                            ip,
                            block_instruction_offsets[ip],
                        );
                        builder
                            .ins()
                            .brif(too_large, fallback, &exit_args, convert, &[]);
                        builder.switch_to_block(convert);
                        builder.seal_block(convert);
                        let truncated = builder.ins().trunc(value);
                        stack.push(builder.ins().fcvt_to_sint(types::I64, truncated));
                    }
                    Op::Math(function) => {
                        let second = if function.arity() == 2 {
                            Some(stack.pop().ok_or_else(|| "stack underflow".to_owned())?)
                        } else {
                            None
                        };
                        let first = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        let first = builder
                            .ins()
                            .bitcast(types::F64, MemFlagsData::new(), first);
                        let second = match second {
                            Some(value) => {
                                builder
                                    .ins()
                                    .bitcast(types::F64, MemFlagsData::new(), value)
                            }
                            None => builder.ins().f64const(0.0),
                        };
                        let code = builder.ins().iconst(types::I64, i64::from(function.code()));
                        let call = builder.ins().call(math_helper, &[code, first, second]);
                        let result = builder.inst_results(call)[0];
                        // NaN marks a domain error or non-finite result; the VM replays the call
                        // so the program fails with exactly the error the VM would raise.
                        let invalid = builder.ins().fcmp(FloatCC::Unordered, result, result);
                        let okay = builder.create_block();
                        let exit_args = step_exit_args(
                            &mut builder,
                            steps_var,
                            ip,
                            block_instruction_offsets[ip],
                        );
                        builder.ins().brif(invalid, fallback, &exit_args, okay, &[]);
                        builder.switch_to_block(okay);
                        builder.seal_block(okay);
                        stack.push(
                            builder
                                .ins()
                                .bitcast(types::I64, MemFlagsData::new(), result),
                        );
                    }
                    Op::FloatSqrt => {
                        let value = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        let value = builder
                            .ins()
                            .bitcast(types::F64, MemFlagsData::new(), value);
                        let zero = builder.ins().f64const(0.0);
                        let is_negative = builder.ins().fcmp(FloatCC::LessThan, value, zero);
                        let continue_sqrt = builder.create_block();
                        let exit_args = step_exit_args(
                            &mut builder,
                            steps_var,
                            ip,
                            block_instruction_offsets[ip] + 1,
                        );
                        builder.ins().brif(
                            is_negative,
                            math_domain,
                            &exit_args,
                            continue_sqrt,
                            &[],
                        );
                        builder.switch_to_block(continue_sqrt);
                        builder.seal_block(continue_sqrt);
                        let result = builder.ins().sqrt(value);
                        emit_float_finite_guard(
                            &mut builder,
                            result,
                            float_nonfinite,
                            steps_var,
                            ip,
                            block_instruction_offsets[ip] + 1,
                        );
                        stack.push(
                            builder
                                .ins()
                                .bitcast(types::I64, MemFlagsData::new(), result),
                        );
                    }
                    Op::IntegerDivide | Op::FloorDivide | Op::Remainder => {
                        let right = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        let left = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        let constant_power_of_two_divisor = if ip > 0
                            && leader_indices[ip].is_none()
                        {
                            let decode_divisor = |value: i64, negated: bool| {
                                let negative = value < 0 || negated;
                                let magnitude = value.unsigned_abs();
                                (value != 0
                                    && !(negative && magnitude == 1)
                                    && magnitude.is_power_of_two()
                                    && magnitude <= (1_u64 << 62))
                                    .then_some((magnitude as i64, negative))
                            };
                            function
                                .code
                                .get(ip - 1)
                                .and_then(|previous| match &previous.op {
                                    Op::Const(Value::Int(value)) => value
                                        .to_i64()
                                        .and_then(|value| decode_divisor(value, false)),
                                    Op::Negate if ip >= 2 && leader_indices[ip - 1].is_none() => {
                                        function.code.get(ip - 2).and_then(|literal| {
                                            if let Op::Const(Value::Int(value)) = &literal.op {
                                                value.to_i64().and_then(|value| {
                                                    (value > 0)
                                                        .then(|| decode_divisor(value, true))
                                                        .flatten()
                                                })
                                            } else {
                                                None
                                            }
                                        })
                                    }
                                    _ => None,
                                })
                        } else {
                            None
                        };
                        if let Some((divisor, negative_divisor)) = constant_power_of_two_divisor
                            .filter(|_| {
                                matches!(
                                    instruction.op,
                                    Op::IntegerDivide | Op::FloorDivide | Op::Remainder
                                )
                            })
                        {
                            if negative_divisor {
                                let shift = (divisor as u64).trailing_zeros() as i64;
                                let zero = builder.ins().iconst(types::I64, 0);
                                if matches!(instruction.op, Op::FloorDivide) {
                                    let floor_quotient = builder.ins().sshr_imm_s(left, shift);
                                    let mask = builder.ins().iconst(types::I64, divisor - 1);
                                    let remainder = builder.ins().band(left, mask);
                                    let remainder_nonzero =
                                        builder.ins().icmp(IntCC::NotEqual, remainder, zero);
                                    let one = builder.ins().iconst(types::I64, 1);
                                    let adjustment =
                                        builder.ins().select(remainder_nonzero, one, zero);
                                    let ceiling = builder.ins().iadd(floor_quotient, adjustment);
                                    stack.push(builder.ins().isub(zero, ceiling));
                                } else if matches!(instruction.op, Op::IntegerDivide) {
                                    // Compute truncation for the positive magnitude, then flip the sign.
                                    let negative =
                                        builder.ins().icmp(IntCC::SignedLessThan, left, zero);
                                    let bias = builder.ins().iconst(types::I64, divisor - 1);
                                    let bias = builder.ins().select(negative, bias, zero);
                                    let adjusted = builder.ins().iadd(left, bias);
                                    let quotient = builder.ins().sshr_imm_s(adjusted, shift);
                                    stack.push(builder.ins().isub(zero, quotient));
                                } else {
                                    let mask = builder.ins().iconst(types::I64, divisor - 1);
                                    let remainder = builder.ins().band(left, mask);
                                    let remainder_nonzero =
                                        builder.ins().icmp(IntCC::NotEqual, remainder, zero);
                                    let divisor_value = builder.ins().iconst(types::I64, divisor);
                                    let adjusted = builder.ins().isub(remainder, divisor_value);
                                    stack.push(builder.ins().select(
                                        remainder_nonzero,
                                        adjusted,
                                        zero,
                                    ));
                                }
                            } else {
                                if matches!(instruction.op, Op::FloorDivide) {
                                    let shift = (divisor as u64).trailing_zeros() as i64;
                                    if shift == 0 {
                                        stack.push(left);
                                    } else {
                                        stack.push(builder.ins().sshr_imm_s(left, shift));
                                    }
                                } else if matches!(instruction.op, Op::IntegerDivide) {
                                    let shift = (divisor as u64).trailing_zeros() as i64;
                                    if shift == 0 {
                                        stack.push(left);
                                    } else {
                                        // Bias negative values so this keeps `/`'s truncation toward zero.
                                        let zero = builder.ins().iconst(types::I64, 0);
                                        let negative =
                                            builder.ins().icmp(IntCC::SignedLessThan, left, zero);
                                        let bias = builder.ins().iconst(types::I64, divisor - 1);
                                        let bias = builder.ins().select(negative, bias, zero);
                                        let adjusted = builder.ins().iadd(left, bias);
                                        stack.push(builder.ins().sshr_imm_s(adjusted, shift));
                                    }
                                } else if divisor == 1 {
                                    stack.push(builder.ins().iconst(types::I64, 0));
                                } else {
                                    let mask = builder.ins().iconst(types::I64, divisor - 1);
                                    stack.push(builder.ins().band(left, mask));
                                }
                            }
                        } else {
                            let zero = builder.ins().iconst(types::I64, 0);
                            let is_zero = builder.ins().icmp(IntCC::Equal, right, zero);
                            let nonzero = builder.create_block();
                            let exit_args = step_exit_args(
                                &mut builder,
                                steps_var,
                                ip,
                                block_instruction_offsets[ip] + 1,
                            );
                            builder
                                .ins()
                                .brif(is_zero, divide_zero, &exit_args, nonzero, &[]);
                            builder.switch_to_block(nonzero);
                            builder.seal_block(nonzero);
                            let one = builder.ins().iconst(types::I64, 1);
                            let may_side_exit = native_integer_overflow_operation_at(
                                &instruction.op,
                                stack_types[ip]
                                    .as_ref()
                                    .map_or(&[], |types| types.as_slice()),
                                function,
                                ip,
                                &leader_indices,
                            );
                            let known_divisor =
                                native_constant_integer_operand(function, ip, &leader_indices);
                            let needs_overflow_safety = if matches!(instruction.op, Op::Remainder) {
                                known_divisor.is_none_or(|divisor| divisor == -1)
                            } else {
                                may_side_exit
                            };
                            let (quotient, truncating) = if needs_overflow_safety {
                                let min = builder.ins().iconst(types::I64, i64::MIN);
                                let minus_one = builder.ins().iconst(types::I64, -1);
                                let is_min = builder.ins().icmp(IntCC::Equal, left, min);
                                let is_minus_one =
                                    builder.ins().icmp(IntCC::Equal, right, minus_one);
                                let overflow = builder.ins().band(is_min, is_minus_one);
                                if may_side_exit {
                                    let local_tags = continuation_local_tags(
                                        function,
                                        &type_states,
                                        ip,
                                        records,
                                    );
                                    let stack_tags = continuation_stack_tags(
                                        &type_states,
                                        ip,
                                        instruction_stack.len(),
                                        records,
                                    );
                                    emit_native_overflow_side_exit(
                                        &mut builder,
                                        overflow,
                                        continuation_codegen,
                                        ip,
                                        block_instruction_offsets[ip],
                                        &local_tags,
                                        &instruction_stack,
                                        &stack_tags,
                                    );
                                }
                                let safe_right = builder.ins().select(overflow, one, right);
                                let quotient = builder.ins().sdiv(left, safe_right);
                                let truncating = builder.ins().srem(left, safe_right);
                                let truncating = builder.ins().select(overflow, zero, truncating);
                                (quotient, truncating)
                            } else {
                                (
                                    builder.ins().sdiv(left, right),
                                    builder.ins().srem(left, right),
                                )
                            };
                            let left_negative =
                                builder.ins().icmp(IntCC::SignedLessThan, left, zero);
                            let right_negative =
                                builder.ins().icmp(IntCC::SignedLessThan, right, zero);
                            let signs_differ =
                                builder
                                    .ins()
                                    .icmp(IntCC::NotEqual, left_negative, right_negative);
                            let remainder_nonzero =
                                builder.ins().icmp(IntCC::NotEqual, truncating, zero);
                            let adjust = builder.ins().band(signs_differ, remainder_nonzero);
                            if matches!(instruction.op, Op::Remainder) {
                                let adjusted = builder.ins().iadd(truncating, right);
                                stack.push(builder.ins().select(adjust, adjusted, truncating));
                            } else if matches!(instruction.op, Op::FloorDivide) {
                                let adjusted = builder.ins().isub(quotient, one);
                                stack.push(builder.ins().select(adjust, adjusted, quotient));
                            } else {
                                stack.push(quotient);
                            }
                        }
                    }
                    Op::Print => {
                        let value = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        let value_type = stack_types[ip]
                            .as_ref()
                            .and_then(|types| types.last())
                            .ok_or_else(|| "missing printed value type".to_owned())?;
                        let kind = builder.ins().iconst(
                            types::I64,
                            native_print_kind(value_type, records)
                                .ok_or_else(|| "unsupported native print value".to_owned())?,
                        );
                        let printed = builder.ins().call(print, &[arena_pointer, value, kind]);
                        let printed = builder.inst_results(printed)[0];
                        let zero = builder.ins().iconst(types::I32, 0);
                        let succeeded = builder.ins().icmp(IntCC::NotEqual, printed, zero);
                        let success = builder.create_block();
                        let exit_args = step_exit_args(
                            &mut builder,
                            steps_var,
                            ip,
                            block_instruction_offsets[ip] + 1,
                        );
                        builder
                            .ins()
                            .brif(succeeded, success, &[], fallback, &exit_args);
                        builder.switch_to_block(success);
                        builder.seal_block(success);
                    }
                    Op::IsOk | Op::IsSome => {
                        let handle = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        let pointer = native_tagged_value_pointer(&mut builder, ptr, handle);
                        let kind_offset =
                            i32::try_from(std::mem::offset_of!(NativeTaggedValue, kind))
                                .map_err(|_| "tagged value layout is invalid".to_owned())?;
                        let kind = builder.ins().load(
                            types::I64,
                            MemFlagsData::new(),
                            pointer,
                            kind_offset,
                        );
                        let expected_kind = if matches!(&instruction.op, Op::IsOk) {
                            NATIVE_TAGGED_RESULT_OK
                        } else {
                            NATIVE_TAGGED_OPTION_SOME
                        };
                        let expected = builder.ins().iconst(types::I64, expected_kind);
                        let matched = builder.ins().icmp(IntCC::Equal, kind, expected);
                        stack.push(builder.ins().uextend(types::I64, matched));
                    }
                    Op::Unwrap | Op::GetError | Op::TryResult => {
                        let input_type = stack_types[ip]
                            .as_ref()
                            .and_then(|types| types.last())
                            .ok_or_else(|| "missing tagged input type".to_owned())?;
                        let output_type = stack_types
                            .get(ip + 1)
                            .and_then(Option::as_ref)
                            .and_then(|types| types.last())
                            .ok_or_else(|| "missing tagged output type".to_owned())?;
                        let expected_kind = match (&instruction.op, input_type) {
                            (Op::Unwrap | Op::TryResult, Type::Result(_, _)) => {
                                NATIVE_TAGGED_RESULT_OK
                            }
                            (Op::Unwrap, Type::Option(_)) => NATIVE_TAGGED_OPTION_SOME,
                            (Op::GetError, Type::Result(_, _)) => NATIVE_TAGGED_RESULT_ERR,
                            _ => return Err("invalid native tagged extraction".into()),
                        };
                        let handle = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        // `?` on an `Err` returns it as it stands, as `return` would: a
                        // tagged value of one `Result` type serves another with the same
                        // error.
                        if matches!(instruction.op, Op::TryResult) {
                            let pointer = native_tagged_value_pointer(&mut builder, ptr, handle);
                            let kind_offset =
                                i32::try_from(std::mem::offset_of!(NativeTaggedValue, kind))
                                    .map_err(|_| "tagged value layout is invalid".to_owned())?;
                            let kind = builder.ins().load(
                                types::I64,
                                MemFlagsData::new(),
                                pointer,
                                kind_offset,
                            );
                            let is_error = builder.ins().icmp_imm_s(
                                IntCC::Equal,
                                kind,
                                NATIVE_TAGGED_RESULT_ERR,
                            );
                            let leaves = builder.create_block();
                            let stays = builder.create_block();
                            builder.ins().brif(is_error, leaves, &[], stays, &[]);
                            builder.switch_to_block(leaves);
                            builder.seal_block(leaves);
                            // The instructions of this block up to and including this one.
                            let completed = block_instruction_offsets[ip] + 1;
                            let steps = step_count_after(&mut builder, steps_var, completed);
                            let remaining = fuel_count_after(&mut builder, fuel_var, completed);
                            store_output(&mut builder, result_pointer, 0, handle);
                            let calls = builder.use_var(native_calls_var);
                            emit_success(&mut builder, output_pointer, steps, remaining, calls);
                            builder.switch_to_block(stays);
                            builder.seal_block(stays);
                        }
                        let local_tags =
                            continuation_local_tags(function, &type_states, ip, records);
                        let stack_tags = continuation_stack_tags(
                            &type_states,
                            ip,
                            instruction_stack.len(),
                            records,
                        );
                        let value = emit_native_tagged_value_extract(
                            &mut builder,
                            ptr,
                            handle,
                            expected_kind,
                            native_bridge_tag(output_type),
                            continuation_codegen,
                            ip,
                            block_instruction_offsets[ip],
                            &local_tags,
                            &instruction_stack,
                            &stack_tags,
                        )?;
                        let value = emit_adopted_list(
                            &mut builder,
                            make_tagged_value,
                            arena_pointer,
                            value,
                            output_type,
                            continuation_codegen,
                            ip,
                            block_instruction_offsets[ip],
                            &local_tags,
                            &instruction_stack,
                            &stack_tags,
                        );
                        stack.push(value);
                    }
                    Op::MakeOk | Op::MakeErr | Op::MakeSome | Op::MakeNone => {
                        let (kind, payload_type, payload) = match &instruction.op {
                            Op::MakeOk => (
                                NATIVE_TAGGED_RESULT_OK,
                                stack_types[ip]
                                    .as_ref()
                                    .and_then(|types| types.last())
                                    .cloned(),
                                stack.pop(),
                            ),
                            Op::MakeErr => (
                                NATIVE_TAGGED_RESULT_ERR,
                                stack_types[ip]
                                    .as_ref()
                                    .and_then(|types| types.last())
                                    .cloned(),
                                stack.pop(),
                            ),
                            Op::MakeSome => (
                                NATIVE_TAGGED_OPTION_SOME,
                                stack_types[ip]
                                    .as_ref()
                                    .and_then(|types| types.last())
                                    .cloned(),
                                stack.pop(),
                            ),
                            Op::MakeNone => (NATIVE_TAGGED_OPTION_NONE, None, None),
                            _ => unreachable!(),
                        };
                        let kind = builder.ins().iconst(types::I64, kind);
                        // A record with a native layout (scalars, and lists too) is a
                        // descriptor over words in this function's frame, so the arena copies
                        // it and the tagged value holds the copy.
                        let payload_tag = match payload_type.as_ref() {
                            Some(ty) if layout_record_index(ty, records).is_some() => {
                                let record_index = layout_record_index(ty, records)
                                    .ok_or_else(|| "record definition is missing".to_owned())?;
                                native_record_bridge_tag(record_index)
                                    .ok_or_else(|| "native record tag overflow".to_owned())?
                            }
                            other => other.map_or(0, native_bridge_tag),
                        };
                        let payload_tag = builder.ins().iconst(types::I64, payload_tag);
                        let payload =
                            payload.unwrap_or_else(|| builder.ins().iconst(types::I64, 0));
                        let tagged_value = builder.ins().call(
                            make_tagged_value,
                            &[arena_pointer, kind, payload_tag, payload],
                        );
                        let tagged_value = builder.inst_results(tagged_value)[0];
                        let zero = builder.ins().iconst(types::I64, 0);
                        let succeeded = builder.ins().icmp(IntCC::NotEqual, tagged_value, zero);
                        let success = builder.create_block();
                        let failure = builder.create_block();
                        builder.ins().brif(succeeded, success, &[], failure, &[]);
                        builder.switch_to_block(failure);
                        let local_tags =
                            continuation_local_tags(function, &type_states, ip, records);
                        let stack_tags = continuation_stack_tags(
                            &type_states,
                            ip,
                            instruction_stack.len(),
                            records,
                        );
                        emit_native_capture_exit(
                            &mut builder,
                            continuation_codegen,
                            ip,
                            block_instruction_offsets[ip],
                            &local_tags,
                            &instruction_stack,
                            &stack_tags,
                        );
                        builder.seal_block(failure);
                        builder.switch_to_block(success);
                        stack.push(tagged_value);
                        builder.seal_block(success);
                    }
                    Op::Array(guion_model::ArrayFunction::Size, _) if array_plan[ip] & 1 == 0 => {
                        // The number of elements is the view's own length.
                        let array = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        let length = builder.ins().load(
                            types::I64,
                            MemFlagsData::new(),
                            array,
                            std::mem::offset_of!(NativeArrayView, len) as i32,
                        );
                        stack.push(length);
                    }
                    Op::Array(
                        guion_model::ArrayFunction::Get,
                        guion_model::ElementType::F64
                        | guion_model::ElementType::I64
                        | guion_model::ElementType::Bool,
                    ) if array_plan[ip] & 1 == 0 => {
                        // One bounds check, then a load from the array's own buffer. An
                        // index outside the array leaves machine code, and the interpreter
                        // raises the error, so its code and message are the interpreter's.
                        let index = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        let array = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        let length = builder.ins().load(
                            types::I64,
                            MemFlagsData::new(),
                            array,
                            std::mem::offset_of!(NativeArrayView, len) as i32,
                        );
                        // Unsigned comparison also rejects negative signed indices.
                        let in_bounds = builder.ins().icmp(IntCC::UnsignedLessThan, index, length);
                        let load_item = builder.create_block();
                        let fault_args = step_exit_args(
                            &mut builder,
                            steps_var,
                            ip,
                            block_instruction_offsets[ip] + 1,
                        );
                        builder
                            .ins()
                            .brif(in_bounds, load_item, &[], fallback, &fault_args);
                        builder.switch_to_block(load_item);
                        let data = builder.ins().load(
                            ptr,
                            MemFlagsData::new(),
                            array,
                            std::mem::offset_of!(NativeArrayView, data) as i32,
                        );
                        let value = if matches!(
                            &instruction.op,
                            Op::Array(_, guion_model::ElementType::Bool)
                        ) {
                            // One byte, 0 or 1, for a Bool.
                            let item_address = builder.ins().iadd(data, index);
                            let byte =
                                builder
                                    .ins()
                                    .load(types::I8, MemFlagsData::new(), item_address, 0);
                            builder.ins().uextend(types::I64, byte)
                        } else {
                            let byte_offset = builder.ins().ishl_imm_u(index, 3);
                            let item_address = builder.ins().iadd(data, byte_offset);
                            builder
                                .ins()
                                .load(types::I64, MemFlagsData::new(), item_address, 0)
                        };
                        stack.push(value);
                        builder.seal_block(load_item);
                    }
                    Op::JsonTryText
                    | Op::JsonTryGet
                    | Op::JsonTryInt
                    | Op::JsonParse
                    | Op::FileNextLine
                    | Op::Args
                    | Op::Array(_, _)
                    | Op::List(_)
                    | Op::MakeTypedMap(_)
                    | Op::JsonArray
                    | Op::MapKeys
                    | Op::JsonIndex
                    | Op::TextChars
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
                    | Op::JsonGet
                    | Op::JsonStringify
                    | Op::JsonObject
                    | Op::JsonInt
                    | Op::MapHas
                    | Op::JsonText
                    | Op::FileOpenLines
                    | Op::FileClose
                    | Op::TextCollapseWhitespace
                    | Op::TimeParseTimestamp
                    | Op::TimeFormatUtc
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
                    | Op::FileErrorColumn
                    | Op::Frames(_) => {
                        let argument_count = native_direct_argument_count(&instruction.op)
                            .ok_or_else(|| "missing direct native argument count".to_owned())?;
                        let input_types = stack_types[ip]
                            .as_ref()
                            .ok_or_else(|| "missing native bridge input types".to_owned())?;
                        let argument_start = input_types
                            .len()
                            .checked_sub(argument_count)
                            .ok_or_else(|| "native bridge stack underflow".to_owned())?;
                        let arguments = stack.split_off(argument_start);
                        if matches!(instruction.op, Op::Array(_, _))
                            && array_plan[ip] & (ARRAY_PLAN_AT_RUN_TIME * 0b111) != 0
                        {
                            let released = match function.code.get(ip + 1).map(|next| &next.op) {
                                Some(Op::Store(target)) => Some(*target),
                                _ => None,
                            };
                            let locals = type_states
                                .locals_at_ip
                                .get(ip)
                                .and_then(Option::as_ref)
                                .ok_or_else(|| "missing local types".to_owned())?;
                            let mut sole_bits = builder.ins().iconst(types::I8, 0);
                            for (operand, argument) in arguments.iter().enumerate() {
                                if array_plan[ip] & (ARRAY_PLAN_AT_RUN_TIME << operand) == 0 {
                                    continue;
                                }
                                let array_type = &input_types[argument_start + operand];
                                let mut holders = Vec::new();
                                for (slot, ty) in locals.iter().enumerate() {
                                    if ty.as_ref() != Some(array_type) {
                                        continue;
                                    }
                                    let local = builder.use_var(local_vars[slot]);
                                    if Some(slot) == released {
                                        // The interpreter empties the local the result is
                                        // stored back to when it holds the first operand.
                                        let first =
                                            builder.ins().icmp(IntCC::Equal, local, arguments[0]);
                                        let zero = builder.ins().iconst(ptr, 0);
                                        let kept = builder.ins().select(first, zero, local);
                                        holders.push(kept);
                                    } else {
                                        holders.push(local);
                                    }
                                }
                                for (below, ty) in stack.iter().zip(input_types.iter()) {
                                    if ty == array_type {
                                        holders.push(*below);
                                    }
                                }
                                for (other, other_value) in arguments.iter().enumerate() {
                                    if other != operand
                                        && &input_types[argument_start + other] == array_type
                                    {
                                        holders.push(*other_value);
                                    }
                                }
                                let sole = emit_sole_holder(
                                    &mut builder,
                                    *argument,
                                    &holders,
                                    NATIVE_ARRAY_OWNED_OFFSET,
                                );
                                let shifted = builder.ins().ishl_imm_u(sole, operand as i64);
                                sole_bits = builder.ins().bor(sole_bits, shifted);
                            }
                            builder.ins().store(
                                MemFlagsData::new(),
                                sole_bits,
                                arena_pointer,
                                std::mem::offset_of!(NativeListArena, array_sole_operands) as i32,
                            );
                        }
                        let result_type = stack_types
                            .get(ip + 1)
                            .and_then(Option::as_ref)
                            .and_then(|types| types.last())
                            .ok_or_else(|| "missing direct native result type".to_owned())?;
                        let operation_index = native_direct_operation_index(&instruction.op)
                            .ok_or_else(|| "missing direct native operation".to_owned())?;
                        let local_tags =
                            continuation_local_tags(function, &type_states, ip, records);
                        let stack_tags = continuation_stack_tags(
                            &type_states,
                            ip,
                            instruction_stack.len(),
                            records,
                        );
                        // `array_sum` and the element-wise kernels with a scalar over an
                        // `Array[f64]` run as machine code's own loops, with the kernel's
                        // results, errors and charges; anything else they meet (another element
                        // type, an array the kernel splits over threads, a division by zero, a
                        // sum that is not finite) goes to the kernel below.
                        let fast = array_f64_fast_kernel(&instruction.op, array_plan[ip]);
                        let done = fast.map(|_| {
                            let done = builder.create_block();
                            builder.append_block_param(done, types::I64);
                            done
                        });
                        if let (Some(fast), Some(done)) = (fast, done) {
                            let kernel = builder.create_block();
                            let raised = builder.create_block();
                            let site = builder.ins().iconst(
                                types::I64,
                                ((continuation_codegen.function_index as i64) << 32)
                                    | (ip as i64 & 0xFFFF_FFFF),
                            );
                            emit_array_f64_fast_kernel(
                                &mut builder,
                                ptr,
                                fast,
                                &arguments,
                                ArrayKernelHelpers {
                                    arena: arena_pointer,
                                    site,
                                    target: array_f64_target,
                                    raise: array_f64_raise,
                                    release: array_release,
                                    sum: array_sum_f64,
                                },
                                kernel,
                                raised,
                                done,
                            );
                            builder.switch_to_block(raised);
                            builder.seal_block(raised);
                            emit_native_capture_exit(
                                &mut builder,
                                continuation_codegen,
                                ip,
                                block_instruction_offsets[ip],
                                &local_tags,
                                &instruction_stack,
                                &stack_tags,
                            );
                            builder.switch_to_block(kernel);
                            builder.seal_block(kernel);
                        }
                        // A list of machine code's own goes to a host operation by its type,
                        // so the runtime can read it as the interpreter's value.
                        let list_tags: Vec<Option<i64>> = if matches!(
                            instruction.op,
                            Op::Xml(_) | Op::Charset(_) | Op::Frames(_) | Op::BytesFromInts
                        ) {
                            input_types[argument_start..]
                                .iter()
                                .map(|ty| {
                                    matches!(ty, Type::List(_)).then(|| native_list_bridge_tag(ty))
                                })
                                .collect()
                        } else {
                            Vec::new()
                        };
                        let result = emit_native_direct_operation_call_with_argument_tag_overrides(
                            &mut builder,
                            ptr,
                            direct_operations[operation_index],
                            continuation_codegen,
                            ip,
                            block_instruction_offsets[ip],
                            &arguments,
                            &input_types[argument_start..],
                            &list_tags,
                            result_type,
                            &local_tags,
                            &instruction_stack,
                            &stack_tags,
                        )?;
                        match done {
                            Some(done) => {
                                builder.ins().jump(done, &[BlockArg::Value(result)]);
                                builder.switch_to_block(done);
                                builder.seal_block(done);
                                stack.push(builder.block_params(done)[0]);
                            }
                            None => stack.push(result),
                        }
                    }
                    Op::PrintErr => {
                        let value = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        let input_type = stack_types[ip]
                            .as_ref()
                            .and_then(|types| types.last())
                            .ok_or_else(|| "missing stderr value type".to_owned())?;
                        if input_type != &Type::Text {
                            return Err("native stderr currently requires Text".into());
                        }
                        let operation_index = native_direct_operation_index(&instruction.op)
                            .ok_or_else(|| "missing direct native stderr operation".to_owned())?;
                        let local_tags =
                            continuation_local_tags(function, &type_states, ip, records);
                        let stack_tags = continuation_stack_tags(
                            &type_states,
                            ip,
                            instruction_stack.len(),
                            records,
                        );
                        let _ = emit_native_direct_operation_call(
                            &mut builder,
                            ptr,
                            direct_operations[operation_index],
                            continuation_codegen,
                            ip,
                            block_instruction_offsets[ip],
                            &[value],
                            std::slice::from_ref(input_type),
                            &Type::Unit,
                            &local_tags,
                            &instruction_stack,
                            &stack_tags,
                        )?;
                    }
                    Op::Return => {
                        let completed_instructions = block_instruction_counts[block_for_ip[ip]];
                        let steps =
                            step_count_after(&mut builder, steps_var, completed_instructions);
                        let remaining_fuel =
                            fuel_count_after(&mut builder, fuel_var, completed_instructions);
                        builder.def_var(fuel_var, remaining_fuel);
                        let value = stack.pop().ok_or_else(|| "stack underflow".to_owned())?;
                        let native_record_words_result = match &function.result {
                            Type::Record(name) => records
                                .iter()
                                .find(|record| record.name == *name)
                                .and_then(|record| native_record_words(record, records)),
                            _ => None,
                        };
                        if let Some(words) = native_record_words_result {
                            let fields = builder.ins().load(
                                ptr,
                                MemFlagsData::new(),
                                value,
                                std::mem::offset_of!(NativeRecord, fields) as i32,
                            );
                            for field_index in 0..words {
                                let address =
                                    builder.ins().iadd_imm_s(fields, (field_index * 8) as i64);
                                let field =
                                    builder
                                        .ins()
                                        .load(types::I64, MemFlagsData::new(), address, 0);
                                store_output(
                                    &mut builder,
                                    result_pointer,
                                    field_index as i32,
                                    field,
                                );
                            }
                        } else {
                            store_output(&mut builder, result_pointer, 0, value);
                        }
                        let unused_fuel = builder.use_var(fuel_var);
                        let calls = builder.use_var(native_calls_var);
                        emit_success(&mut builder, output_pointer, steps, unused_fuel, calls);
                        continue;
                    }
                    _ => return Err("unsupported instruction".into()),
                }
                // A list or array read out of a record or a list, in a function that decides at
                // run time whether to update such a value in place: the container holds it, so
                // it is marked as not owned, and an update copies it, as the interpreter's update
                // of a value with a second holder does (`counted_list_push_local`,
                // `ArrayTracking`).
                // One number of a list in a map is read without the list (`map_item_from`).
                if matches!(instruction.op, Op::GetField(_, _) | Op::Index)
                    && map_item_from.is_none()
                    && !fresh_array_reads[ip]
                {
                    let read_type = stack_types
                        .get(ip + 1)
                        .and_then(Option::as_ref)
                        .and_then(|types| types.last());
                    let owned_offset = match read_type {
                        Some(Type::List(item)) if counted_pushes && counted_list_item(item) => {
                            Some(NATIVE_LIST_OWNED_OFFSET)
                        }
                        Some(Type::Array(_)) if array_counted_at_run_time => {
                            Some(NATIVE_ARRAY_OWNED_OFFSET)
                        }
                        _ => None,
                    };
                    if let Some(owned_offset) = owned_offset {
                        let read = *stack.last().ok_or_else(|| "stack underflow".to_owned())?;
                        let cleared = builder.ins().iconst(types::I8, 0);
                        builder
                            .ins()
                            .store(MemFlagsData::new(), cleared, read, owned_offset);
                    }
                }
                if ip + 1 >= function.code.len() {
                    return Err("missing function terminator".into());
                }
                if let Some(next_block) = leader_indices[ip + 1] {
                    if !ends_block_with_a_call(&instruction.op) {
                        let completed_instructions = block_instruction_counts[block_for_ip[ip]];
                        let block_steps =
                            step_count_after(&mut builder, steps_var, completed_instructions);
                        builder.def_var(steps_var, block_steps);
                        let remaining_fuel =
                            fuel_count_after(&mut builder, fuel_var, completed_instructions);
                        builder.def_var(fuel_var, remaining_fuel);
                    }
                    let block_args: Vec<_> = stack.iter().copied().map(BlockArg::Value).collect();
                    builder.ins().jump(blocks[next_block], &block_args);
                }
            }

            if let Some((block, [fault_ip, completed, first, second])) = int2_continuation_state {
                builder.switch_to_block(block);
                let int2_function_index = builder
                    .ins()
                    .iconst(types::I64, index.min(i64::MAX as usize) as i64);
                let no_caller = builder.ins().iconst(types::I64, -1);
                let capture = builder.ins().call(
                    capture_vm_continuation_int2,
                    &[
                        arena_pointer,
                        int2_function_index,
                        fault_ip,
                        depth_value,
                        first,
                        second,
                        no_caller,
                    ],
                );
                let captured = builder.inst_results(capture)[0];
                let zero_status = builder.ins().iconst(types::I32, 0);
                let capture_succeeded = builder.ins().icmp(IntCC::NotEqual, captured, zero_status);
                let steps = builder.use_var(steps_var);
                let retried_instruction_count = builder.ins().iadd_imm_s(completed, 1);
                builder.ins().brif(
                    capture_succeeded,
                    continuation_exit,
                    &[BlockArg::Value(fault_ip), BlockArg::Value(completed)],
                    fallback,
                    &[
                        BlockArg::Value(steps),
                        BlockArg::Value(fault_ip),
                        BlockArg::Value(retried_instruction_count),
                    ],
                );
            }

            if let Some((block, [fault_ip, completed])) = continuation_exit_state {
                builder.switch_to_block(block);
                let reserved_fuel = builder.use_var(fuel_var);
                let unused_fuel = builder.ins().isub(reserved_fuel, completed);
                store_output(&mut builder, output_pointer, 5, unused_fuel);
                let completed_steps = builder.use_var(steps_var);
                let steps = builder.ins().iadd(completed_steps, completed);
                let calls = builder.use_var(native_calls_var);
                emit_exit(
                    &mut builder,
                    output_pointer,
                    1,
                    steps,
                    fault_ip,
                    index,
                    calls,
                );
            }

            for ((block, status), params) in [
                (fallback, 1),
                (divide_zero, 2),
                (float_nonfinite, 4),
                (math_domain, 7),
                (cancelled, 6),
            ]
            .into_iter()
            .zip(exit_params)
            {
                builder.switch_to_block(block);
                let reserved_fuel = builder.use_var(fuel_var);
                let completed_instructions = params[2];
                let unused_fuel = builder.ins().isub(reserved_fuel, completed_instructions);
                store_output(&mut builder, output_pointer, 5, unused_fuel);
                let calls = builder.use_var(native_calls_var);
                let steps = builder.ins().iadd(params[0], params[2]);
                emit_exit(
                    &mut builder,
                    output_pointer,
                    status,
                    steps,
                    params[1],
                    index,
                    calls,
                );
            }
            builder.seal_all_blocks();
            builder.finalize(target_config);
            let mut exits = vec![
                fallback,
                divide_zero,
                float_nonfinite,
                math_domain,
                cancelled,
            ];
            exits.extend(continuation_exit_state.map(|(block, _)| block));
            exits.extend(int2_continuation_state.map(|(block, _)| block));
            exits
        };
        // What the instructions became, and apart from it what leaving machine code adds.
        let ir_blocks = context.func.layout.blocks().count();
        let ir_instructions = context.func.dfg.num_insts();
        cold_exits::split(&mut context.func, ptr, &exits);
        let exit_instructions = context.func.dfg.num_insts() - ir_instructions;
        let lowering_nanoseconds = lowering_start.elapsed().as_nanos().min(u64::MAX as u128) as u64;
        let verification_start = Instant::now();
        if let Err(errors) =
            cranelift_codegen::verifier::verify_function(&context.func, self.module.isa())
        {
            return Err(format!(
                "native IR verification failed:\n{errors}\n{}",
                context.func
            ));
        }
        let verification_nanoseconds = verification_start
            .elapsed()
            .as_nanos()
            .min(u64::MAX as u128) as u64;
        let define_start = Instant::now();
        self.module
            .define_function(function_id, &mut context)
            .map_err(|error| error.to_string())?;
        // The frame below the frame pointer (spills, stack slots, saved registers, outgoing
        // arguments) and the frame record and return address above it.
        let frame_bytes = context
            .compiled_code()
            .and_then(|code| code.buffer.frame_layout())
            .map(|layout| layout.frame_to_fp_offset as usize)
            .ok_or_else(|| "compiled code has no frame layout".to_owned())?;
        self.max_frame_bytes = self
            .max_frame_bytes
            .max(frame_bytes.saturating_add(machine_stack::FRAME_RECORD_BYTES));
        let define_nanoseconds = define_start.elapsed().as_nanos().min(u64::MAX as u128) as u64;
        self.module.clear_context(&mut context);
        Ok(NativeFunctionCompileProfile {
            name: function.name.clone(),
            bytecode_instructions: function.code.len(),
            bytecode_blocks: leader_indices
                .iter()
                .filter(|leader| leader.is_some())
                .count(),
            cranelift_ir_blocks: ir_blocks,
            cranelift_ir_instructions: ir_instructions,
            cranelift_ir_exit_instructions: exit_instructions,
            lowering_nanoseconds,
            verification_nanoseconds,
            define_nanoseconds,
        })
    }
}

// The operands are separate Cranelift values and a continuation snapshot; keeping them
// explicit makes the generated call ABI and side-exit state auditable at the call site.
#[allow(clippy::too_many_arguments)]
fn emit_native_direct_operation_call(
    builder: &mut FunctionBuilder<'_>,
    pointer_type: cranelift_codegen::ir::Type,
    direct_operation: FuncRef,
    codegen: NativeContinuationCodegen<'_>,
    ip: usize,
    completed_in_block: usize,
    arguments: &[cranelift_codegen::ir::Value],
    argument_types: &[Type],
    result_type: &Type,
    local_tags: &[i64],
    stack_values: &[cranelift_codegen::ir::Value],
    stack_tags: &[i64],
) -> Result<cranelift_codegen::ir::Value, String> {
    emit_native_direct_operation_call_with_argument_tag_overrides(
        builder,
        pointer_type,
        direct_operation,
        codegen,
        ip,
        completed_in_block,
        arguments,
        argument_types,
        &[],
        result_type,
        local_tags,
        stack_values,
        stack_tags,
    )
}

#[allow(clippy::too_many_arguments)]
fn emit_native_direct_operation_call_with_argument_tag_overrides(
    builder: &mut FunctionBuilder<'_>,
    pointer_type: cranelift_codegen::ir::Type,
    direct_operation: FuncRef,
    codegen: NativeContinuationCodegen<'_>,
    ip: usize,
    completed_in_block: usize,
    arguments: &[cranelift_codegen::ir::Value],
    argument_types: &[Type],
    argument_tag_overrides: &[Option<i64>],
    result_type: &Type,
    local_tags: &[i64],
    stack_values: &[cranelift_codegen::ir::Value],
    stack_tags: &[i64],
) -> Result<cranelift_codegen::ir::Value, String> {
    if arguments.len() != argument_types.len() || arguments.len() > NATIVE_BRIDGE_MAX_ARGUMENTS {
        return Err("direct native operation has an invalid argument layout".into());
    }
    let zero = builder.ins().iconst(types::I64, 0);
    let mut operation_arguments = Vec::with_capacity(2 * NATIVE_BRIDGE_MAX_ARGUMENTS);
    for index in 0..NATIVE_BRIDGE_MAX_ARGUMENTS {
        operation_arguments.push(arguments.get(index).copied().unwrap_or(zero));
        let tag = argument_tag_overrides
            .get(index)
            .copied()
            .flatten()
            .or_else(|| argument_types.get(index).map(native_bridge_tag))
            .unwrap_or(0);
        operation_arguments.push(builder.ins().iconst(types::I64, tag));
    }
    let function_index = builder.ins().iconst(
        types::I64,
        codegen.function_index.min(i64::MAX as usize) as i64,
    );
    let instruction_index = builder
        .ins()
        .iconst(types::I64, ip.min(i64::MAX as usize) as i64);
    let result_tag = builder
        .ins()
        .iconst(types::I64, native_bridge_tag(result_type));
    let result_slot =
        builder.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, 8, 3));
    let result_pointer = builder.ins().stack_addr(pointer_type, result_slot, 0);
    let mut call_arguments = Vec::with_capacity(2 * NATIVE_BRIDGE_MAX_ARGUMENTS + 7);
    call_arguments.extend([
        codegen.arena,
        function_index,
        instruction_index,
        codegen.depth,
    ]);
    call_arguments.extend(operation_arguments);
    call_arguments.extend([result_tag, result_pointer]);
    let call = builder.ins().call(direct_operation, &call_arguments);
    let status = builder.inst_results(call)[0];
    let zero_status = builder.ins().iconst(types::I32, 0);
    let succeeded = builder.ins().icmp(IntCC::NotEqual, status, zero_status);
    let success = builder.create_block();
    let failure = builder.create_block();
    builder.ins().brif(succeeded, success, &[], failure, &[]);
    builder.switch_to_block(failure);
    emit_native_capture_exit(
        builder,
        codegen,
        ip,
        completed_in_block,
        local_tags,
        stack_values,
        stack_tags,
    );
    builder.seal_block(failure);
    builder.switch_to_block(success);
    let result = builder
        .ins()
        .load(types::I64, MemFlagsData::new(), result_pointer, 0);
    builder.seal_block(success);
    Ok(result)
}

fn native_tagged_value_pointer(
    builder: &mut FunctionBuilder<'_>,
    pointer_type: cranelift_codegen::ir::Type,
    handle: cranelift_codegen::ir::Value,
) -> cranelift_codegen::ir::Value {
    let address = builder.ins().ineg(handle);
    if pointer_type == types::I64 {
        address
    } else {
        builder.ins().ireduce(pointer_type, address)
    }
}

/// `emit_rows::emit_row_alone` for the row the local `slot` names.
#[allow(clippy::too_many_arguments)]
fn emit_named_row(
    module: &mut JITModule,
    builder: &mut FunctionBuilder<'_>,
    arena: cranelift_codegen::ir::Value,
    held_types: &[Option<Type>],
    local_vars: &[Variable],
    row_places: &[Option<Variable>],
    slot: usize,
    helper: &mut impl FnMut(&mut JITModule, &mut cranelift_codegen::ir::Function, usize) -> FuncRef,
) -> cranelift_codegen::ir::Value {
    let row = builder.use_var(local_vars[slot]);
    let at = match row_places[slot] {
        Some(place) => builder.use_var(place),
        None => builder.ins().iconst(types::I64, 0),
    };
    let mut outers = Vec::new();
    for (other, ty) in held_types.iter().enumerate() {
        if matches!(ty, Some(Type::List(item)) if Some(&**item) == held_types[slot].as_ref()) {
            outers.push(builder.use_var(local_vars[other]));
        }
    }
    let planes = match &held_types[slot] {
        Some(ty) => planes_of(
            builder,
            held_types,
            local_vars,
            &Type::List(Box::new(ty.clone())),
        ),
        None => Vec::new(),
    };
    let helper = helper(module, builder.func, emit_rows::ROW_ALONE);
    emit_rows::emit_row_alone(builder, helper, arena, row, at, [&outers, &planes])
}

/// The safepoint kind of a list of rows, or of a list of such lists.
fn rows_safepoint_tag(ty: &Type) -> i64 {
    let (mut depth, mut item) = (0, ty);
    while let Type::List(inner) = item {
        depth += 1;
        item = inner;
    }
    match (depth, item) {
        (2, Type::Float64) => crate::NATIVE_SAFEPOINT_FLOAT_ROWS_TAG,
        (2, Type::Text) => crate::NATIVE_SAFEPOINT_TEXT_ROWS_TAG,
        (2, _) => crate::NATIVE_SAFEPOINT_INT_ROWS_TAG,
        (_, Type::Float64) => crate::NATIVE_SAFEPOINT_FLOAT_PLANES_TAG,
        (_, Type::Text) => crate::NATIVE_SAFEPOINT_TEXT_PLANES_TAG,
        _ => crate::NATIVE_SAFEPOINT_INT_PLANES_TAG,
    }
}

/// The function's lists of lists of type `rows`: a row one of `rows` holds may be in one of those
/// too.
fn planes_of(
    builder: &mut FunctionBuilder<'_>,
    held_types: &[Option<Type>],
    local_vars: &[Variable],
    rows: &Type,
) -> Vec<cranelift_codegen::ir::Value> {
    held_types
        .iter()
        .enumerate()
        .filter(|(_, ty)| matches!(ty, Some(Type::List(item)) if **item == *rows))
        .map(|(other, _)| builder.use_var(local_vars[other]))
        .collect()
}

/// Whether a value of this type holds a list.
fn type_holds_list(ty: &Type) -> bool {
    match ty {
        Type::List(_) => true,
        Type::Option(inner) => type_holds_list(inner),
        Type::Result(ok, error) => type_holds_list(ok) || type_holds_list(error),
        _ => false,
    }
}

/// `value`, or where `ty` is a list, the native list for it: the interpreter's own list, which an
/// `Option`, a `Result` or a map holds, is adopted as one, and a list machine code made is as it
/// is.
#[allow(clippy::too_many_arguments)]
fn emit_adopted_list(
    builder: &mut FunctionBuilder<'_>,
    make_tagged_value: FuncRef,
    arena_pointer: cranelift_codegen::ir::Value,
    value: cranelift_codegen::ir::Value,
    ty: &Type,
    continuation_codegen: NativeContinuationCodegen<'_>,
    instruction_index: usize,
    instruction_offset: usize,
    local_tags: &[i64],
    instruction_stack: &[cranelift_codegen::ir::Value],
    stack_tags: &[i64],
) -> cranelift_codegen::ir::Value {
    if !matches!(ty, Type::List(_)) {
        return value;
    }
    let adopt = builder.ins().iconst(types::I64, crate::NATIVE_ADOPT_LIST);
    let type_id = builder.ins().iconst(types::I64, crate::intern_type(ty));
    let call = builder
        .ins()
        .call(make_tagged_value, &[arena_pointer, adopt, type_id, value]);
    let adopted = builder.inst_results(call)[0];
    let zero = builder.ins().iconst(types::I64, 0);
    let succeeded = builder.ins().icmp(IntCC::NotEqual, adopted, zero);
    let success = builder.create_block();
    let failure = builder.create_block();
    builder.ins().brif(succeeded, success, &[], failure, &[]);
    builder.switch_to_block(failure);
    emit_native_capture_exit(
        builder,
        continuation_codegen,
        instruction_index,
        instruction_offset,
        local_tags,
        instruction_stack,
        stack_tags,
    );
    builder.seal_block(failure);
    builder.switch_to_block(success);
    builder.seal_block(success);
    adopted
}

#[allow(clippy::too_many_arguments)]
fn emit_native_tagged_value_extract(
    builder: &mut FunctionBuilder<'_>,
    pointer_type: cranelift_codegen::ir::Type,
    handle: cranelift_codegen::ir::Value,
    expected_kind: i64,
    expected_payload_tag: i64,
    codegen: NativeContinuationCodegen<'_>,
    ip: usize,
    completed_in_block: usize,
    local_tags: &[i64],
    stack_values: &[cranelift_codegen::ir::Value],
    stack_tags: &[i64],
) -> Result<cranelift_codegen::ir::Value, String> {
    let pointer = native_tagged_value_pointer(builder, pointer_type, handle);
    let kind_offset = i32::try_from(std::mem::offset_of!(NativeTaggedValue, kind))
        .map_err(|_| "tagged value layout is invalid".to_owned())?;
    let payload_tag_offset = i32::try_from(std::mem::offset_of!(NativeTaggedValue, payload_tag))
        .map_err(|_| "tagged value layout is invalid".to_owned())?;
    let payload_offset = i32::try_from(std::mem::offset_of!(NativeTaggedValue, payload))
        .map_err(|_| "tagged value layout is invalid".to_owned())?;
    let kind = builder
        .ins()
        .load(types::I64, MemFlagsData::new(), pointer, kind_offset);
    let expected_kind = builder.ins().iconst(types::I64, expected_kind);
    let kind_matches = builder.ins().icmp(IntCC::Equal, kind, expected_kind);
    let payload_tag =
        builder
            .ins()
            .load(types::I64, MemFlagsData::new(), pointer, payload_tag_offset);
    let expected_payload_tag = builder.ins().iconst(types::I64, expected_payload_tag);
    let payload_matches = builder
        .ins()
        .icmp(IntCC::Equal, payload_tag, expected_payload_tag);
    let can_extract = builder.ins().band(kind_matches, payload_matches);
    let success = builder.create_block();
    let side_exit = builder.create_block();
    builder
        .ins()
        .brif(can_extract, success, &[], side_exit, &[]);
    builder.switch_to_block(side_exit);
    emit_native_capture_exit(
        builder,
        codegen,
        ip,
        completed_in_block,
        local_tags,
        stack_values,
        stack_tags,
    );
    builder.seal_block(side_exit);
    builder.switch_to_block(success);
    let value = builder
        .ins()
        .load(types::I64, MemFlagsData::new(), pointer, payload_offset);
    builder.seal_block(success);
    Ok(value)
}

// The operands are separate Cranelift values and a continuation snapshot; keeping them
// explicit makes the generated call ABI and side-exit state auditable at the call site.
/// How `native_lists_equal` is told the type of the lists it compares.
fn compared_list_code(list: &Type) -> i64 {
    match list {
        Type::List(item) => match **item {
            Type::Int | Type::Bool => crate::LISTS_OF_WORDS,
            Type::Float64 => crate::LISTS_OF_FLOATS,
            Type::Text => crate::LISTS_OF_TEXT,
            _ => crate::intern_type(list),
        },
        _ => crate::intern_type(list),
    }
}

/// Whether all that happens to the value of type `read` the `Index` at `ip` reads out of a map is
/// that one number of it is read next: an item of a list, at a name or a constant, a list's
/// length, or a field of a record.
fn reads_one_number(
    function: &Function,
    leaders: &[Option<usize>],
    ip: usize,
    read: &Type,
    records: &[guion_model::RecordDefinition],
) -> bool {
    let follows = |at: usize| {
        leaders
            .get(at)
            .is_some_and(Option::is_none)
            .then(|| &function.code[at].op)
    };
    match follows(ip + 1) {
        Some(Op::GetField(record, field)) => {
            matches!(read, Type::Record(_))
                && records
                    .get(*record)
                    .and_then(|record| record.fields.get(*field))
                    .is_some_and(|field| native_scalar(&field.ty))
        }
        Some(Op::Length) => collections::is_number_list(read),
        Some(Op::Load(_) | Op::Const(Value::Int(_))) => {
            collections::is_number_list(read) && matches!(follows(ip + 2), Some(Op::Index))
        }
        _ => false,
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_native_make_record_call(
    builder: &mut FunctionBuilder<'_>,
    pointer_type: cranelift_codegen::ir::Type,
    make_record: FuncRef,
    codegen: NativeContinuationCodegen<'_>,
    ip: usize,
    completed_in_block: usize,
    arguments: &[cranelift_codegen::ir::Value],
    argument_types: &[Type],
    result_type: &Type,
    records: &[guion_model::RecordDefinition],
    local_tags: &[i64],
    stack_values: &[cranelift_codegen::ir::Value],
    stack_tags: &[i64],
) -> Result<cranelift_codegen::ir::Value, String> {
    if arguments.len() != argument_types.len() {
        return Err("native record arguments do not match their inferred types".into());
    }
    let array_bytes = u32::try_from(arguments.len().max(1).saturating_mul(8))
        .map_err(|_| "native record field frame is too large".to_owned())?;
    let values_slot = builder.create_sized_stack_slot(StackSlotData::new(
        StackSlotKind::ExplicitSlot,
        array_bytes,
        3,
    ));
    let tags_slot = builder.create_sized_stack_slot(StackSlotData::new(
        StackSlotKind::ExplicitSlot,
        array_bytes,
        3,
    ));
    for (index, (value, ty)) in arguments.iter().zip(argument_types).enumerate() {
        let offset = i32::try_from(index.saturating_mul(8))
            .map_err(|_| "native record field offset is too large".to_owned())?;
        let value_address = builder.ins().stack_addr(pointer_type, values_slot, offset);
        builder
            .ins()
            .store(MemFlagsData::new(), *value, value_address, 0);
        let tag_address = builder.ins().stack_addr(pointer_type, tags_slot, offset);
        // A field holding a native-layout record is passed as a record pointer, not a handle.
        let native_record = match ty {
            Type::Record(name) => records.iter().position(|record| {
                record.name == *name && native_record_has_native_layout(record, records)
            }),
            _ => None,
        };
        let tag = match native_record {
            Some(record_index) => native_record_bridge_tag(record_index)
                .ok_or_else(|| "native record tag overflow".to_owned())?,
            None if matches!(ty, Type::List(_)) => native_list_bridge_tag(ty),
            None => native_bridge_tag(ty),
        };
        let tag = builder.ins().iconst(types::I64, tag);
        builder
            .ins()
            .store(MemFlagsData::new(), tag, tag_address, 0);
    }
    let values_pointer = builder.ins().stack_addr(pointer_type, values_slot, 0);
    let tags_pointer = builder.ins().stack_addr(pointer_type, tags_slot, 0);
    let function_index = builder.ins().iconst(
        types::I64,
        codegen.function_index.min(i64::MAX as usize) as i64,
    );
    let instruction_index = builder
        .ins()
        .iconst(types::I64, ip.min(i64::MAX as usize) as i64);
    let count = builder
        .ins()
        .iconst(types::I64, arguments.len().min(i64::MAX as usize) as i64);
    let result_tag = builder
        .ins()
        .iconst(types::I64, native_bridge_tag(result_type));
    let result_slot =
        builder.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, 8, 3));
    let result_pointer = builder.ins().stack_addr(pointer_type, result_slot, 0);
    let call = builder.ins().call(
        make_record,
        &[
            codegen.arena,
            function_index,
            instruction_index,
            codegen.depth,
            values_pointer,
            tags_pointer,
            count,
            result_tag,
            result_pointer,
        ],
    );
    let status = builder.inst_results(call)[0];
    let zero_status = builder.ins().iconst(types::I32, 0);
    let succeeded = builder.ins().icmp(IntCC::NotEqual, status, zero_status);
    let success = builder.create_block();
    let failure = builder.create_block();
    builder.ins().brif(succeeded, success, &[], failure, &[]);
    builder.switch_to_block(failure);
    emit_native_capture_exit(
        builder,
        codegen,
        ip,
        completed_in_block,
        local_tags,
        stack_values,
        stack_tags,
    );
    builder.seal_block(failure);
    builder.switch_to_block(success);
    let result = builder
        .ins()
        .load(types::I64, MemFlagsData::new(), result_pointer, 0);
    builder.seal_block(success);
    Ok(result)
}

fn step_count_after(
    builder: &mut FunctionBuilder<'_>,
    steps_var: Variable,
    completed_instructions: usize,
) -> cranelift_codegen::ir::Value {
    let steps = builder.use_var(steps_var);
    builder
        .ins()
        .iadd_imm_s(steps, completed_instructions.min(i64::MAX as usize) as i64)
}

fn fuel_count_after(
    builder: &mut FunctionBuilder<'_>,
    fuel_var: Variable,
    completed_instructions: usize,
) -> cranelift_codegen::ir::Value {
    let remaining_fuel = builder.use_var(fuel_var);
    builder.ins().iadd_imm_s(
        remaining_fuel,
        -(completed_instructions.min(i64::MAX as usize) as i64),
    )
}

/// Carries on when `word` is not 0; 0 has the interpreter run the function.
fn emit_or_fallback(
    builder: &mut FunctionBuilder<'_>,
    word: cranelift_codegen::ir::Value,
    steps_var: Variable,
    ip: usize,
    completed: usize,
    fallback: cranelift_codegen::ir::Block,
) {
    let succeeded = builder.ins().icmp_imm_s(IntCC::NotEqual, word, 0);
    let success = builder.create_block();
    let exit_args = step_exit_args(builder, steps_var, ip, completed);
    builder
        .ins()
        .brif(succeeded, success, &[], fallback, &exit_args);
    builder.switch_to_block(success);
    builder.seal_block(success);
}

fn step_exit_args(
    builder: &mut FunctionBuilder<'_>,
    steps_var: Variable,
    ip: usize,
    completed_instructions: usize,
) -> [BlockArg; 3] {
    let steps = builder.use_var(steps_var);
    let fault_ip = builder.ins().iconst(types::I64, ip as i64);
    let completed_instructions = builder.ins().iconst(
        types::I64,
        completed_instructions.min(i64::MAX as usize) as i64,
    );
    [
        BlockArg::Value(steps),
        BlockArg::Value(fault_ip),
        BlockArg::Value(completed_instructions),
    ]
}

fn emit_continuation_pairs(
    builder: &mut FunctionBuilder<'_>,
    pointer_type: cranelift_codegen::ir::Type,
    values: &[cranelift_codegen::ir::Value],
    tags: &[i64],
) -> cranelift_codegen::ir::Value {
    if values.is_empty() {
        return builder.ins().iconst(pointer_type, 0);
    }
    let slot_size = values.len().saturating_mul(16).min(u32::MAX as usize) as u32;
    let slot = builder.create_sized_stack_slot(StackSlotData::new(
        StackSlotKind::ExplicitSlot,
        slot_size,
        3,
    ));
    let address = builder.ins().stack_addr(pointer_type, slot, 0);
    for (index, value) in values.iter().enumerate() {
        let tag = builder
            .ins()
            .iconst(types::I64, tags.get(index).copied().unwrap_or(-1));
        let offset = (index.saturating_mul(16)).min(i32::MAX as usize) as i32;
        builder
            .ins()
            .store(MemFlagsData::new(), tag, address, offset);
        builder.ins().store(
            MemFlagsData::new(),
            *value,
            address,
            offset.saturating_add(8),
        );
    }
    address
}

fn emit_local_continuation_triples(
    builder: &mut FunctionBuilder<'_>,
    pointer_type: cranelift_codegen::ir::Type,
    slots: &[usize],
    values: &[cranelift_codegen::ir::Value],
    tags: &[i64],
) -> cranelift_codegen::ir::Value {
    if slots.is_empty() {
        return builder.ins().iconst(pointer_type, 0);
    }
    let slot_size = slots.len().saturating_mul(24).min(u32::MAX as usize) as u32;
    let slot = builder.create_sized_stack_slot(StackSlotData::new(
        StackSlotKind::ExplicitSlot,
        slot_size,
        3,
    ));
    let address = builder.ins().stack_addr(pointer_type, slot, 0);
    for (index, (local, value)) in slots.iter().zip(values).enumerate() {
        let offset = index.saturating_mul(24).min(i32::MAX as usize) as i32;
        let local_slot = *local;
        let local_value = builder
            .ins()
            .iconst(types::I64, local_slot.min(i64::MAX as usize) as i64);
        let tag = builder
            .ins()
            .iconst(types::I64, tags.get(local_slot).copied().unwrap_or(-1));
        builder
            .ins()
            .store(MemFlagsData::new(), local_value, address, offset);
        builder
            .ins()
            .store(MemFlagsData::new(), tag, address, offset.saturating_add(8));
        builder.ins().store(
            MemFlagsData::new(),
            *value,
            address,
            offset.saturating_add(16),
        );
    }
    address
}

// This helper lowers three distinct callback ABIs (fixed int pairs, fixed values, and
// variable snapshots) from one compiler-state snapshot.
#[allow(clippy::too_many_arguments)]
fn emit_native_continuation_capture(
    builder: &mut FunctionBuilder<'_>,
    pointer_type: cranelift_codegen::ir::Type,
    capture: FuncRef,
    arena: cranelift_codegen::ir::Value,
    function_index: usize,
    resume_ip: usize,
    depth: cranelift_codegen::ir::Value,
    local_vars: &[Variable],
    live_locals_at_ip: &[Vec<usize>],
    capture_int2: FuncRef,
    capture_fixed: FuncRef,
    local_tags: &[i64],
    stack_values: &[cranelift_codegen::ir::Value],
    stack_tags: &[i64],
    caller_ip: i64,
) -> cranelift_codegen::ir::Value {
    let local_slots = live_locals_at_ip
        .get(resume_ip)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    if local_slots.is_empty()
        && stack_values.len() == 2
        && stack_tags.first() == Some(&NATIVE_BRIDGE_TAG_INT)
        && stack_tags.get(1) == Some(&NATIVE_BRIDGE_TAG_INT)
    {
        let function_index = builder
            .ins()
            .iconst(types::I64, function_index.min(i64::MAX as usize) as i64);
        let resume_ip = builder
            .ins()
            .iconst(types::I64, resume_ip.min(i64::MAX as usize) as i64);
        let caller_ip = builder.ins().iconst(types::I64, caller_ip);
        let call = builder.ins().call(
            capture_int2,
            &[
                arena,
                function_index,
                resume_ip,
                depth,
                stack_values[0],
                stack_values[1],
                caller_ip,
            ],
        );
        return builder.inst_results(call)[0];
    }
    if local_slots.is_empty() && stack_values.len() <= 2 {
        let zero = builder.ins().iconst(types::I64, 0);
        let stack_count = builder
            .ins()
            .iconst(types::I64, stack_values.len().min(i64::MAX as usize) as i64);
        let first = stack_values.first().copied().unwrap_or(zero);
        let first_tag = builder
            .ins()
            .iconst(types::I64, stack_tags.first().copied().unwrap_or(-1));
        let second = stack_values.get(1).copied().unwrap_or(zero);
        let second_tag = builder
            .ins()
            .iconst(types::I64, stack_tags.get(1).copied().unwrap_or(-1));
        let function_index = builder
            .ins()
            .iconst(types::I64, function_index.min(i64::MAX as usize) as i64);
        let resume_ip = builder
            .ins()
            .iconst(types::I64, resume_ip.min(i64::MAX as usize) as i64);
        let caller_ip = builder.ins().iconst(types::I64, caller_ip);
        let call = builder.ins().call(
            capture_fixed,
            &[
                arena,
                function_index,
                resume_ip,
                depth,
                stack_count,
                first,
                first_tag,
                second,
                second_tag,
                caller_ip,
            ],
        );
        return builder.inst_results(call)[0];
    }
    let local_values: Vec<_> = local_slots
        .iter()
        .filter_map(|slot| {
            local_vars
                .get(*slot)
                .map(|variable| builder.use_var(*variable))
        })
        .collect();
    let locals_pointer = emit_local_continuation_triples(
        builder,
        pointer_type,
        local_slots,
        &local_values,
        local_tags,
    );
    let stack_pointer = emit_continuation_pairs(builder, pointer_type, stack_values, stack_tags);
    let function_index = builder
        .ins()
        .iconst(types::I64, function_index.min(i64::MAX as usize) as i64);
    let resume_ip = builder
        .ins()
        .iconst(types::I64, resume_ip.min(i64::MAX as usize) as i64);
    let local_count = builder
        .ins()
        .iconst(types::I64, local_values.len().min(i64::MAX as usize) as i64);
    let stack_count = builder
        .ins()
        .iconst(types::I64, stack_values.len().min(i64::MAX as usize) as i64);
    let caller_ip = builder.ins().iconst(types::I64, caller_ip);
    let call = builder.ins().call(
        capture,
        &[
            arena,
            function_index,
            resume_ip,
            depth,
            locals_pointer,
            local_count,
            stack_pointer,
            stack_count,
            caller_ip,
        ],
    );
    builder.inst_results(call)[0]
}

#[derive(Clone, Copy)]
struct NativeContinuationCodegen<'a> {
    pointer_type: cranelift_codegen::ir::Type,
    capture: FuncRef,
    capture_int2: FuncRef,
    capture_fixed: FuncRef,
    arena: cranelift_codegen::ir::Value,
    function_index: usize,
    depth: cranelift_codegen::ir::Value,
    local_vars: &'a [Variable],
    live_locals_at_ip: &'a [Vec<usize>],
    steps_var: Variable,
    fallback: cranelift_codegen::ir::Block,
    continuation_exit: cranelift_codegen::ir::Block,
    int2_continuation_exit: cranelift_codegen::ir::Block,
    use_int2_continuation_exit: bool,
}

// The values describe the exact VM state to capture if generated arithmetic overflows.
#[allow(clippy::too_many_arguments)]
fn emit_native_overflow_side_exit(
    builder: &mut FunctionBuilder<'_>,
    overflow: cranelift_codegen::ir::Value,
    codegen: NativeContinuationCodegen<'_>,
    ip: usize,
    completed_in_block: usize,
    local_tags: &[i64],
    stack_values: &[cranelift_codegen::ir::Value],
    stack_tags: &[i64],
) {
    let safe = builder.create_block();
    if codegen.live_locals_at_ip.get(ip).is_some_and(Vec::is_empty)
        && codegen.use_int2_continuation_exit
        && stack_values.len() == 2
        && stack_tags.first() == Some(&NATIVE_BRIDGE_TAG_INT)
        && stack_tags.get(1) == Some(&NATIVE_BRIDGE_TAG_INT)
    {
        let fault_ip = builder.ins().iconst(types::I64, ip as i64);
        let completed = builder
            .ins()
            .iconst(types::I64, completed_in_block.min(i64::MAX as usize) as i64);
        builder.ins().brif(
            overflow,
            codegen.int2_continuation_exit,
            &[
                BlockArg::Value(fault_ip),
                BlockArg::Value(completed),
                BlockArg::Value(stack_values[0]),
                BlockArg::Value(stack_values[1]),
            ],
            safe,
            &[],
        );
        builder.switch_to_block(safe);
        builder.seal_block(safe);
        return;
    }
    let overflow_exit = builder.create_block();
    builder.ins().brif(overflow, overflow_exit, &[], safe, &[]);

    builder.switch_to_block(overflow_exit);
    emit_native_capture_exit(
        builder,
        codegen,
        ip,
        completed_in_block,
        local_tags,
        stack_values,
        stack_tags,
    );
    builder.seal_block(overflow_exit);
    builder.switch_to_block(safe);
    builder.seal_block(safe);
}

fn emit_native_capture_exit(
    builder: &mut FunctionBuilder<'_>,
    codegen: NativeContinuationCodegen<'_>,
    ip: usize,
    completed_in_block: usize,
    local_tags: &[i64],
    stack_values: &[cranelift_codegen::ir::Value],
    stack_tags: &[i64],
) {
    let captured = emit_native_continuation_capture(
        builder,
        codegen.pointer_type,
        codegen.capture,
        codegen.arena,
        codegen.function_index,
        ip,
        codegen.depth,
        codegen.local_vars,
        codegen.live_locals_at_ip,
        codegen.capture_int2,
        codegen.capture_fixed,
        local_tags,
        stack_values,
        stack_tags,
        -1,
    );
    let zero = builder.ins().iconst(types::I32, 0);
    let captured = builder.ins().icmp(IntCC::NotEqual, captured, zero);
    let fallback_args = step_exit_args(
        builder,
        codegen.steps_var,
        ip,
        completed_in_block.saturating_add(1),
    );
    let fault_ip = builder.ins().iconst(types::I64, ip as i64);
    let completed = builder
        .ins()
        .iconst(types::I64, completed_in_block.min(i64::MAX as usize) as i64);
    builder.ins().brif(
        captured,
        codegen.continuation_exit,
        &[BlockArg::Value(fault_ip), BlockArg::Value(completed)],
        codegen.fallback,
        &fallback_args,
    );
}

/// The SplitMix64 output function on a 64-bit register, with wrapping multiplication.
fn emit_splitmix64_mix(
    builder: &mut FunctionBuilder<'_>,
    value: cranelift_codegen::ir::Value,
) -> cranelift_codegen::ir::Value {
    let mut z = value;
    for (shift, multiplier) in [(30, 0xBF58_476D_1CE4_E5B9_u64), (27, 0x94D0_49BB_1331_11EB)] {
        let shifted = builder.ins().ushr_imm_u(z, shift);
        let mixed = builder.ins().bxor(z, shifted);
        z = builder.ins().imul_imm_s(mixed, multiplier as i64);
    }
    let shifted = builder.ins().ushr_imm_u(z, 31);
    builder.ins().bxor(z, shifted)
}

fn emit_float_finite_guard(
    builder: &mut FunctionBuilder<'_>,
    value: cranelift_codegen::ir::Value,
    failure: cranelift_codegen::ir::Block,
    steps_var: Variable,
    ip: usize,
    completed_instructions: usize,
) {
    let max = builder.ins().f64const(f64::MAX);
    let min = builder.ins().f64const(-f64::MAX);
    let too_large = builder
        .ins()
        .fcmp(FloatCC::UnorderedOrGreaterThan, value, max);
    let too_small = builder.ins().fcmp(FloatCC::UnorderedOrLessThan, value, min);
    let invalid = builder.ins().bor(too_large, too_small);
    let okay = builder.create_block();
    let exit_args = step_exit_args(builder, steps_var, ip, completed_instructions);
    builder.ins().brif(invalid, failure, &exit_args, okay, &[]);
    builder.switch_to_block(okay);
    builder.seal_block(okay);
}

fn emit_success(
    builder: &mut FunctionBuilder<'_>,
    output: cranelift_codegen::ir::Value,
    steps: cranelift_codegen::ir::Value,
    unused_fuel: cranelift_codegen::ir::Value,
    calls: cranelift_codegen::ir::Value,
) {
    store_output(builder, output, 5, unused_fuel);
    store_output(builder, output, 1, steps);
    let zero = builder.ins().iconst(types::I64, 0);
    store_output(builder, output, 2, zero);
    store_output(builder, output, 3, zero);
    store_output(builder, output, 4, calls);
    let success = builder.ins().iconst(types::I32, 0);
    builder.ins().return_(&[success]);
}

fn emit_exit(
    builder: &mut FunctionBuilder<'_>,
    output: cranelift_codegen::ir::Value,
    status: i32,
    steps: cranelift_codegen::ir::Value,
    fault_ip: cranelift_codegen::ir::Value,
    function_index: usize,
    calls: cranelift_codegen::ir::Value,
) {
    let function_index = builder
        .ins()
        .iconst(types::I64, function_index.min(i64::MAX as usize) as i64);
    emit_exit_dynamic(
        builder,
        output,
        status,
        steps,
        fault_ip,
        function_index,
        calls,
    );
}

/// `emit_exit` with the function index known only at run time.
fn emit_exit_dynamic(
    builder: &mut FunctionBuilder<'_>,
    output: cranelift_codegen::ir::Value,
    status: i32,
    steps: cranelift_codegen::ir::Value,
    fault_ip: cranelift_codegen::ir::Value,
    function_index: cranelift_codegen::ir::Value,
    calls: cranelift_codegen::ir::Value,
) {
    store_output(builder, output, 1, steps);
    store_output(builder, output, 2, fault_ip);
    store_output(builder, output, 3, function_index);
    store_output(builder, output, 4, calls);
    let status = builder.ins().iconst(types::I32, i64::from(status));
    builder.ins().return_(&[status]);
}

/// Builds a `NativeRecord` descriptor in a fresh stack slot for `words` words at `fields`.
fn emit_native_record_descriptor(
    builder: &mut FunctionBuilder<'_>,
    pointer_type: types::Type,
    fields: cranelift_codegen::ir::Value,
    words: usize,
) -> cranelift_codegen::ir::Value {
    let slot =
        builder.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, 16, 3));
    let descriptor = builder.ins().stack_addr(pointer_type, slot, 0);
    builder.ins().store(
        MemFlagsData::new(),
        fields,
        descriptor,
        std::mem::offset_of!(NativeRecord, fields) as i32,
    );
    let count = builder.ins().iconst(types::I64, words as i64);
    builder.ins().store(
        MemFlagsData::new(),
        count,
        descriptor,
        std::mem::offset_of!(NativeRecord, len) as i32,
    );
    descriptor
}

/// Copies the `words` words of the record behind `descriptor` to `destination`.
fn emit_native_record_copy(
    builder: &mut FunctionBuilder<'_>,
    pointer_type: types::Type,
    descriptor: cranelift_codegen::ir::Value,
    destination: cranelift_codegen::ir::Value,
    words: usize,
) {
    let source = builder.ins().load(
        pointer_type,
        MemFlagsData::new(),
        descriptor,
        std::mem::offset_of!(NativeRecord, fields) as i32,
    );
    // All words are loaded before any is stored, so a copy onto itself is harmless.
    let values: Vec<_> = (0..words)
        .map(|word| {
            builder
                .ins()
                .load(types::I64, MemFlagsData::new(), source, (word * 8) as i32)
        })
        .collect();
    for (word, value) in values.into_iter().enumerate() {
        builder
            .ins()
            .store(MemFlagsData::new(), value, destination, (word * 8) as i32);
    }
}

fn store_output(
    builder: &mut FunctionBuilder<'_>,
    output: cranelift_codegen::ir::Value,
    slot: i32,
    value: cranelift_codegen::ir::Value,
) {
    let address = builder.ins().iadd_imm_s(output, i64::from(slot * 8));
    builder.ins().store(MemFlagsData::new(), value, address, 0);
}

#[derive(Clone, Copy)]
struct NativeListSetFunctions {
    float_copy: FuncRef,
    int_copy: FuncRef,
    bool_copy: FuncRef,
    float_local: FuncRef,
    int_local: FuncRef,
    bool_local: FuncRef,
}

/// Which of machine code's own `Array[f64]` loops an `Op::Array` runs (see
/// `array_f64_fast_kernel`).
#[derive(Clone, Copy)]
enum ArrayFastKernel {
    /// An element-wise kernel with a scalar: the operation, the kernel's index in
    /// `ArrayFunction::ALL` (for its errors) and the flags `array_f64_target` takes.
    Scalar {
        operation: ScalarOperation,
        function: i64,
        flags: i64,
    },
    /// `array_sum`, and whether the array is a temporary to let go of after it.
    Sum { release: bool },
}

#[derive(Clone, Copy, PartialEq)]
enum ScalarOperation {
    Add,
    Subtract,
    Multiply,
    Divide,
}

/// The loop machine code runs for `op` itself, given the instruction's holder plan, or `None`
/// for the kernel.
fn array_f64_fast_kernel(op: &Op, plan: u8) -> Option<ArrayFastKernel> {
    use guion_model::{ArrayFunction, ElementType};
    let Op::Array(function, ElementType::F64) = op else {
        return None;
    };
    let operation = match function {
        ArrayFunction::Sum => {
            return Some(ArrayFastKernel::Sum {
                release: plan & 1 != 0,
            })
        }
        ArrayFunction::AddScalar => ScalarOperation::Add,
        ArrayFunction::SubScalar => ScalarOperation::Subtract,
        ArrayFunction::MulScalar => ScalarOperation::Multiply,
        ArrayFunction::DivScalar => ScalarOperation::Divide,
        _ => return None,
    };
    let index = ArrayFunction::ALL
        .iter()
        .position(|candidate| candidate == function)?;
    Some(ArrayFastKernel::Scalar {
        operation,
        function: index as i64,
        flags: i64::from(plan & 1 != 0) | (i64::from(plan & ARRAY_PLAN_AT_RUN_TIME != 0) << 1),
    })
}

/// The arena helpers of machine code's own `Array[f64]` loops.
struct ArrayKernelHelpers {
    arena: cranelift_codegen::ir::Value,
    site: cranelift_codegen::ir::Value,
    target: FuncRef,
    raise: FuncRef,
    release: FuncRef,
    sum: FuncRef,
}

/// Emits machine code's own loop for `fast` over `arguments` (the view, and the scalar's bits
/// for a kernel with a scalar). It jumps to `done` with the result, to `raised` when the
/// arena raised the kernel's error, and to `kernel` when the kernel itself must run (nothing
/// has changed then).
#[allow(clippy::too_many_arguments)]
fn emit_array_f64_fast_kernel(
    builder: &mut FunctionBuilder<'_>,
    pointer_type: cranelift_codegen::ir::Type,
    fast: ArrayFastKernel,
    arguments: &[cranelift_codegen::ir::Value],
    helpers: ArrayKernelHelpers,
    kernel: cranelift_codegen::ir::Block,
    raised: cranelift_codegen::ir::Block,
    done: cranelift_codegen::ir::Block,
) {
    let flags = MemFlagsData::new();
    let view = arguments[0];
    let data_offset = std::mem::offset_of!(NativeArrayView, data) as i32;
    let len_offset = std::mem::offset_of!(NativeArrayView, len) as i32;
    let data = builder.ins().load(pointer_type, flags, view, data_offset);
    let len = builder.ins().load(types::I64, flags, view, len_offset);
    let not_finite = |builder: &mut FunctionBuilder<'_>, value| {
        let difference = builder.ins().fsub(value, value);
        builder
            .ins()
            .fcmp(FloatCC::Unordered, difference, difference)
    };
    match fast {
        ArrayFastKernel::Scalar {
            operation,
            function,
            flags: target_flags,
        } => {
            let scalar = builder.ins().bitcast(types::F64, flags, arguments[1]);
            if operation == ScalarOperation::Divide {
                // The kernel raises a division by zero itself.
                let zero = builder.ins().f64const(0.0);
                let by_zero = builder.ins().fcmp(FloatCC::Equal, scalar, zero);
                let divides = builder.create_block();
                builder.ins().brif(by_zero, kernel, &[], divides, &[]);
                builder.switch_to_block(divides);
                builder.seal_block(divides);
            }
            let target_flags = builder.ins().iconst(types::I64, target_flags);
            let call = builder.ins().call(
                helpers.target,
                &[helpers.arena, view, target_flags, helpers.site],
            );
            let target = builder.inst_results(call)[0];
            let decided = builder.create_block();
            let ready = builder.create_block();
            let kernel_runs = builder.ins().icmp_imm_s(IntCC::Equal, target, -1);
            builder.ins().brif(kernel_runs, kernel, &[], decided, &[]);
            builder.switch_to_block(decided);
            builder.seal_block(decided);
            builder.ins().brif(target, ready, &[], raised, &[]);
            builder.switch_to_block(ready);
            builder.seal_block(ready);
            let destination = builder.ins().load(pointer_type, flags, target, data_offset);
            let header = builder.create_block();
            let body = builder.create_block();
            let exit = builder.create_block();
            let index = builder.append_block_param(header, types::I64);
            let bad = builder.append_block_param(header, types::I8);
            let start = builder.ins().iconst(types::I64, 0);
            let clean = builder.ins().iconst(types::I8, 0);
            builder
                .ins()
                .jump(header, &[BlockArg::Value(start), BlockArg::Value(clean)]);
            builder.switch_to_block(header);
            let more = builder.ins().icmp(IntCC::UnsignedLessThan, index, len);
            builder.ins().brif(more, body, &[], exit, &[]);
            builder.switch_to_block(body);
            builder.seal_block(body);
            let offset = builder.ins().ishl_imm_u(index, 3);
            let from = builder.ins().iadd(data, offset);
            let item = builder.ins().load(types::F64, flags, from, 0);
            let result = match operation {
                ScalarOperation::Add => builder.ins().fadd(item, scalar),
                ScalarOperation::Subtract => builder.ins().fsub(item, scalar),
                ScalarOperation::Multiply => builder.ins().fmul(item, scalar),
                ScalarOperation::Divide => builder.ins().fdiv(item, scalar),
            };
            let to = builder.ins().iadd(destination, offset);
            builder.ins().store(flags, result, to, 0);
            let failed = not_finite(builder, result);
            let bad_after = builder.ins().bor(bad, failed);
            let next = builder.ins().iadd_imm_u(index, 1);
            builder
                .ins()
                .jump(header, &[BlockArg::Value(next), BlockArg::Value(bad_after)]);
            builder.seal_block(header);
            builder.switch_to_block(exit);
            builder.seal_block(exit);
            let raise = builder.create_block();
            builder
                .ins()
                .brif(bad, raise, &[], done, &[BlockArg::Value(target)]);
            builder.switch_to_block(raise);
            builder.seal_block(raise);
            let function = builder.ins().iconst(types::I64, function);
            builder.ins().call(
                helpers.raise,
                &[helpers.arena, target, function, helpers.site],
            );
            builder.ins().jump(raised, &[]);
        }
        ArrayFastKernel::Sum { release } => {
            // The kernel's order of additions (`pairwise_sum`): one running sum under 8
            // elements, eight running sums combined in a fixed order up to 128, and halves
            // added recursively beyond (by the host).
            let large = builder.create_block();
            let small = builder.create_block();
            let lanes_header = builder.create_block();
            let lanes_body = builder.create_block();
            let combine = builder.create_block();
            let rest_header = builder.create_block();
            let rest_body = builder.create_block();
            let finish = builder.create_block();
            let total = builder.append_block_param(finish, types::F64);
            let is_large = builder
                .ins()
                .icmp_imm_u(IntCC::UnsignedGreaterThan, len, 128);
            builder.ins().brif(is_large, large, &[], small, &[]);
            builder.switch_to_block(large);
            builder.seal_block(large);
            let call = builder.ins().call(helpers.sum, &[data, len]);
            let large_total = builder.inst_results(call)[0];
            builder.ins().jump(finish, &[BlockArg::Value(large_total)]);
            builder.switch_to_block(small);
            builder.seal_block(small);
            let zero = builder.ins().f64const(0.0);
            let start = builder.ins().iconst(types::I64, 0);
            let few = builder.ins().icmp_imm_u(IntCC::UnsignedLessThan, len, 8);
            let lane_start: Vec<BlockArg> = std::iter::once(BlockArg::Value(start))
                .chain((0..8).map(|_| BlockArg::Value(zero)))
                .collect();
            builder.ins().brif(
                few,
                rest_header,
                &[BlockArg::Value(start), BlockArg::Value(zero)],
                lanes_header,
                &lane_start,
            );
            // Eight running sums over whole chunks of eight.
            let chunk = builder.append_block_param(lanes_header, types::I64);
            let lanes: Vec<_> = (0..8)
                .map(|_| builder.append_block_param(lanes_header, types::F64))
                .collect();
            builder.switch_to_block(lanes_header);
            let chunk_end = builder.ins().iadd_imm_u(chunk, 8);
            let whole = builder
                .ins()
                .icmp(IntCC::UnsignedLessThanOrEqual, chunk_end, len);
            builder.ins().brif(whole, lanes_body, &[], combine, &[]);
            builder.switch_to_block(lanes_body);
            builder.seal_block(lanes_body);
            let offset = builder.ins().ishl_imm_u(chunk, 3);
            let at = builder.ins().iadd(data, offset);
            let mut next_lanes = vec![BlockArg::Value(chunk_end)];
            for (lane, sum) in lanes.iter().enumerate() {
                let item = builder.ins().load(types::F64, flags, at, (lane * 8) as i32);
                next_lanes.push(BlockArg::Value(builder.ins().fadd(*sum, item)));
            }
            builder.ins().jump(lanes_header, &next_lanes);
            builder.seal_block(lanes_header);
            builder.switch_to_block(combine);
            builder.seal_block(combine);
            let first = builder.ins().fadd(lanes[0], lanes[1]);
            let second = builder.ins().fadd(lanes[2], lanes[3]);
            let third = builder.ins().fadd(lanes[4], lanes[5]);
            let fourth = builder.ins().fadd(lanes[6], lanes[7]);
            let left = builder.ins().fadd(first, second);
            let right = builder.ins().fadd(third, fourth);
            let combined = builder.ins().fadd(left, right);
            builder.ins().jump(
                rest_header,
                &[BlockArg::Value(chunk), BlockArg::Value(combined)],
            );
            // One running sum over what is left.
            let index = builder.append_block_param(rest_header, types::I64);
            let running = builder.append_block_param(rest_header, types::F64);
            builder.switch_to_block(rest_header);
            let more = builder.ins().icmp(IntCC::UnsignedLessThan, index, len);
            builder
                .ins()
                .brif(more, rest_body, &[], finish, &[BlockArg::Value(running)]);
            builder.switch_to_block(rest_body);
            builder.seal_block(rest_body);
            let offset = builder.ins().ishl_imm_u(index, 3);
            let at = builder.ins().iadd(data, offset);
            let item = builder.ins().load(types::F64, flags, at, 0);
            let added = builder.ins().fadd(running, item);
            let next = builder.ins().iadd_imm_u(index, 1);
            builder.ins().jump(
                rest_header,
                &[BlockArg::Value(next), BlockArg::Value(added)],
            );
            builder.seal_block(rest_header);
            builder.switch_to_block(finish);
            builder.seal_block(finish);
            // A sum that is not finite is the kernel's error to raise.
            let failed = not_finite(builder, total);
            let finite = builder.create_block();
            builder.ins().brif(failed, kernel, &[], finite, &[]);
            builder.switch_to_block(finite);
            builder.seal_block(finite);
            if release {
                let held = builder.ins().iconst(types::I64, -1);
                builder
                    .ins()
                    .call(helpers.release, &[helpers.arena, view, held]);
            }
            let bits = builder.ins().bitcast(types::I64, flags, total);
            builder.ins().jump(done, &[BlockArg::Value(bits)]);
        }
    }
}

/// 1 (as an `i8`) when the descriptor or view `value` is marked owned (its mark at `owned_offset`)
/// and none of `holders` is the same handle; 0 otherwise.
fn emit_sole_holder(
    builder: &mut FunctionBuilder<'_>,
    value: cranelift_codegen::ir::Value,
    holders: &[cranelift_codegen::ir::Value],
    owned_offset: i32,
) -> cranelift_codegen::ir::Value {
    let owned = builder
        .ins()
        .load(types::I8, MemFlagsData::new(), value, owned_offset);
    let mut held = builder.ins().iconst(types::I8, 0);
    for holder in holders {
        let same = builder.ins().icmp(IntCC::Equal, *holder, value);
        held = builder.ins().bor(held, same);
    }
    let one = builder.ins().iconst(types::I8, 1);
    let not_held = builder.ins().bxor(held, one);
    builder.ins().band(owned, not_held)
}

/// How a list keeps its items (`native_list_kind`): records of words as copies of its own.
fn native_kept_list_kind(item: &Type, records: &[guion_model::RecordDefinition]) -> Option<i64> {
    match layout_record_index(item, records) {
        Some(index) => i64::try_from(index)
            .ok()?
            .checked_add(crate::NATIVE_LIST_RECORD_KIND),
        None => native_list_kind(item),
    }
}

fn native_list_set_function(
    item_type: &Type,
    always_copy: bool,
    functions: NativeListSetFunctions,
) -> Option<FuncRef> {
    match item_type {
        Type::Float64 if always_copy => Some(functions.float_copy),
        Type::Int if always_copy => Some(functions.int_copy),
        Type::Bool if always_copy => Some(functions.bool_copy),
        Type::Float64 => Some(functions.float_local),
        Type::Int => Some(functions.int_local),
        Type::Bool => Some(functions.bool_local),
        _ => None,
    }
}
