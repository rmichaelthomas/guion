//! Register form of a verified function, built at load time.
//!
//! The stack bytecode stays the program of record: spans, jump targets, frames and the
//! native tier all keep using it. This form reads `Load` and `Const` operands where they
//! already live instead of copying them onto the stack, and folds a following `Store` or
//! conditional jump into the instruction that produced the value.
//!
//! Each instruction stands for a contiguous range of original instructions starting at
//! `start`, or, for a jump through a short-circuit test, for the instructions control passes
//! through. Running it charges exactly the fuel and allocation those would. When
//! anything is out of the ordinary (a type the fast path does not handle, an error, a
//! charge that does not fit, an operation with no register form) it changes nothing,
//! rebuilds the stack the original code would have at `start`, and hands back to the stack
//! interpreter, which then produces the exact behavior and error.

use super::*;
use guion_model::ShareAcrossThreads;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    OnceLock,
};

const NO_ENTRY: u32 = u32::MAX;
const NO_RECIPE: u32 = 0;
/// A field whose type is not a record.
const NO_RECORD: u32 = u32::MAX;

/// Where an operand lives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Src {
    Local(u32),
    Const(u32),
    /// Distance from the top of the real stack.
    Stack(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Dest {
    Push,
    Local(u32),
    /// Jump when the produced `Bool` equals `jump_when`.
    Branch {
        target: u32,
        jump_when: bool,
        backward: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// Hand back to the stack interpreter at `start`.
    Exit,
    /// Copy operands still held in locals or constants onto the real stack.
    Materialize,
    Move,
    Pop,
    Jump {
        target: u32,
        backward: bool,
    },
    Not,
    /// A passing `assert` of a comparison; a failing one is left to the stack interpreter.
    AssertValues,
    /// The `Bool` operand of a conditional jump.
    Truth,
    IsOk,
    IsSome,
    Add,
    /// An addition whose result is returned: integers and floats as `Add`, but text leaves to
    /// the stack interpreter, which appends in place once the function's own reference is gone.
    AddBeforeReturn,
    Subtract,
    Multiply,
    IntegerDivide,
    FloorDivide,
    Remainder,
    Equal,
    NotEqual,
    Less,
    LessEqual,
    Greater,
    GreaterEqual,
    Index,
    MapHas,
    /// `map_set` of an existing key of a unique map, assigned back to its own local.
    MapSetLocal,
    /// `set m = map_set(m, k, m[k] + n)`, with `n` an integer operand or, when `unwrap`, the
    /// `unwrap` of one: the entry is found once and updated in place.
    MapAddLocal {
        unwrap: bool,
    },
    Length,
    Unwrap,
    /// `?` on an `Ok`: its value. An `Err` leaves, and the stack interpreter returns it.
    TryOk,
    GetField {
        record: u32,
        field: u32,
        /// The definition of the field's record type, or `NO_RECORD` (see `field_matches`).
        nested: u32,
    },
    /// `Call` of a function that is exactly `Load 0; MakeSome; Return`.
    CallSome,
    /// `Call` of a function that is exactly `MakeNone; Return`.
    CallNone,
    /// `Call` of a small function whose body follows in this program: the arguments move from
    /// the stack to the callee's locals, which sit after the function's own.
    InlineEnter {
        /// Which of `RegisterProgram::inlines`, plus one.
        inline: u32,
    },
    /// `Return` of an inlined call: the callee's locals are released and the caller goes on.
    InlineReturn,
    /// `map_set` of a map held only by this frame's locals, whose result is returned.
    MapSetBeforeReturn,
    MakeOk,
    MakeErr,
    MakeSome,
    MakeRecord {
        record: u32,
        count: u32,
    },
    /// `JsonTryGet` of a key that is present.
    JsonGet,
    /// `JsonTryGet; Unwrap; JsonTryInt`, or `JsonTryGetInt`, of a key that is present and an
    /// `i64`.
    JsonGetInt,
    /// `JsonTryGet; Unwrap; JsonTryText`, or `JsonTryGetText`, of a key that is present and a
    /// string.
    JsonGetText,
    /// `GetField; IsSome` (`some`) or `GetField; IsOk`: the field is looked at where it is.
    GetFieldIs {
        record: u32,
        field: u32,
        nested: u32,
        some: bool,
    },
    /// `GetField; Unwrap` of a field that is an `Ok` or a `Some`.
    GetFieldUnwrap {
        record: u32,
        field: u32,
        nested: u32,
    },
    /// `NumberToText` of an integer within `i64`.
    NumberToText,
    /// `Unwrap; JsonTryInt` of an `Ok` holding an `i64`.
    UnwrapJsonInt,
    /// `Unwrap; JsonTryText` of an `Ok` holding a JSON string.
    UnwrapJsonText,
    /// `TextParseInt` of a short run of digits.
    ParseInt,
    /// `Index; TextParseInt` of a short run of digits.
    IndexParseInt,
    /// `Unwrap; GetField` of an `Ok` or `Some` holding the record.
    UnwrapGetField {
        record: u32,
        field: u32,
        nested: u32,
    },
    TextTrim,
    TextSplit,
    TextSlice,
    TextFind,
    /// `list_push` assigned back to the list's own local.
    ListPush {
        slot: u32,
    },
    /// `list_set` assigned back to the list's own local, when the list is held only there.
    ListSet {
        slot: u32,
    },
    Negate,
    /// A host operation at `op_ip`. Its pending operands go on the stack first.
    Host {
        op_ip: u32,
        check_result: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Instr {
    kind: Kind,
    a: Src,
    b: Src,
    c: Src,
    dest: Dest,
    /// The first original instruction this one stands for.
    start: u32,
    fuel: u32,
    /// How many operands come off the real stack.
    pops: u32,
    /// The `Load`s and `Const`s in the range, charged as the plain instructions would.
    charges_start: u32,
    charges_end: u32,
    /// How to rebuild the stack the original code has at `start`.
    recipe: u32,
    /// The inlined call this instruction is part of (an index into `RegisterProgram::inlines`,
    /// plus one), or zero for the function's own instructions. `start` then counts in the
    /// callee's code.
    inline: u32,
}

/// What the stack interpreter does to the caller's locals when a call starts: a local whose
/// value is dead once the call starts must not keep a second reference alive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AfterCall {
    Nothing,
    /// The result is stored straight back into this local.
    Store(u32),
    /// The result is returned, which ends every local.
    Return,
}

/// A call whose callee is translated in place.
///
/// The callee's instructions charge the fuel and allocation the callee's own frame would, in
/// the same order. Whenever one of them cannot go on in this form, the callee's frame is built
/// as the stack interpreter would have it at that instruction and run there to its return, so
/// errors, traces and limits are those of a real call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Inline {
    function: u32,
    /// The first of the callee's locals among the caller's.
    base: u32,
    locals: u32,
    arguments: u32,
    /// The `Call` in the caller's code.
    call_ip: u32,
    /// Where the caller goes on, with the result on the stack.
    join: u32,
    after: AfterCall,
}

/// How often each inlined call of a program left for a frame of its own, as a running score.
/// A callee that keeps leaving (it calls a function that is not inlined, say) pays for the
/// frame anyway and then finishes in the stack interpreter, so its call stops being run inlined.
/// Both ways give the same results; the score only chooses the faster one.
#[derive(Debug, Default)]
struct LeaveScores(Vec<std::sync::atomic::AtomicI32>);

/// What one leave adds to a call's score; a call that stays takes one off.
const LEAVE_COST: i32 = 16;
/// The score at which a call is no longer run inlined.
const LEAVE_LIMIT: i32 = 128;
/// The lowest score kept, so a long calm run does not outweigh a change of behaviour for ever.
const LEAVE_FLOOR: i32 = -1024;

impl LeaveScores {
    fn new(calls: usize) -> Self {
        Self(
            (0..calls)
                .map(|_| std::sync::atomic::AtomicI32::new(0))
                .collect(),
        )
    }

    #[inline(always)]
    fn too_often(&self, inline: u32) -> bool {
        self.0[inline as usize - 1].load(Ordering::Relaxed) >= LEAVE_LIMIT
    }

    #[inline(always)]
    fn stayed(&self, inline: u32) {
        let score = &self.0[inline as usize - 1];
        let now = score.load(Ordering::Relaxed);
        if now > LEAVE_FLOOR {
            score.store(now - 1, Ordering::Relaxed);
        }
    }

    fn left(&self, inline: u32) {
        let score = &self.0[inline as usize - 1];
        let now = score.load(Ordering::Relaxed);
        if now < LEAVE_LIMIT {
            score.store(now + LEAVE_COST, Ordering::Relaxed);
        }
    }
}

impl Clone for LeaveScores {
    fn clone(&self) -> Self {
        Self::new(self.0.len())
    }
}

/// The scores are a tally of one run and no part of what a program is.
impl PartialEq for LeaveScores {
    fn eq(&self, other: &Self) -> bool {
        self.0.len() == other.0.len()
    }
}

impl Eq for LeaveScores {}

/// Counts of inlined calls, kept in builds with debug assertions so tests can tell that their
/// programs took these paths: calls entered, and calls that left for a frame of their own.
#[cfg(debug_assertions)]
static INLINE_COUNTS: [std::sync::atomic::AtomicU64; 2] = [
    std::sync::atomic::AtomicU64::new(0),
    std::sync::atomic::AtomicU64::new(0),
];

/// How many calls this process has run inlined, and how many of those left for a frame of
/// their own part way. Both are zero in a build without debug assertions.
pub fn inlined_call_counts() -> (u64, u64) {
    #[cfg(debug_assertions)]
    {
        (
            INLINE_COUNTS[0].load(Ordering::Relaxed),
            INLINE_COUNTS[1].load(Ordering::Relaxed),
        )
    }
    #[cfg(not(debug_assertions))]
    {
        (0, 0)
    }
}

/// The most instructions a function may have to be translated into its callers.
pub(crate) const INLINE_MAX_INSTRUCTIONS: usize = 64;
/// The most instructions of callees translated into one function.
const INLINE_BUDGET: usize = 512;
/// The most locals a callee may have to be translated into its callers.
const INLINE_MAX_LOCALS: usize = 32;

/// One function in register form.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegisterProgram {
    code: Vec<Instr>,
    /// Where to enter for each original instruction position.
    entries: Vec<u32>,
    consts: Vec<Value>,
    charges: Vec<Src>,
    recipes: Vec<Vec<Option<Src>>>,
    inlines: Vec<Inline>,
    left: LeaveScores,
    /// The locals a frame needs here: the function's own, then room for an inlined callee's.
    locals: u32,
    required_integer_digits: usize,
    required_text_bytes: usize,
}

/// Build the register form of every function of a verified artifact.
pub fn build_register_programs(artifact: &Artifact) -> RegisterPrograms {
    RegisterPrograms {
        field_records: artifact
            .records
            .iter()
            .map(|record| {
                record
                    .fields
                    .iter()
                    .map(|field| match &field.ty {
                        Type::Record(name) => artifact
                            .records
                            .iter()
                            .position(|definition| definition.name.as_str() == name.as_str())
                            .map_or(NO_RECORD, |index| index as u32),
                        _ => NO_RECORD,
                    })
                    .collect()
            })
            .collect(),
        constructors: artifact
            .functions
            .iter()
            .map(|function| match forwarded_host_operation(function) {
                Some(Op::MakeSome) => Some(Kind::CallSome),
                Some(Op::MakeNone) => Some(Kind::CallNone),
                _ => None,
            })
            .collect(),
        programs: artifact.functions.iter().map(|_| OnceLock::new()).collect(),
        int_maps: OnceLock::new(),
        shared: AtomicBool::new(false),
    }
}

/// One register form per function, translated the first time the function runs: most functions
/// of a large artifact, such as the embedded compiler, never run in a given process.
#[derive(Debug)]
pub struct RegisterPrograms {
    constructors: Vec<Option<Kind>>,
    /// For each record and field, the definition of the field's type if it is a record.
    field_records: Vec<Vec<u32>>,
    programs: Vec<OnceLock<RegisterProgram>>,
    /// Whether the artifact uses `Map[Int, T]`, found when the first function is translated.
    int_maps: OnceLock<bool>,
    /// Set once other threads may run these programs; constants of programs translated
    /// afterwards are shared as they are made.
    shared: AtomicBool,
}

impl RegisterPrograms {
    pub(super) fn get(&self, index: usize, artifact: &Artifact) -> Option<&RegisterProgram> {
        let function = artifact.functions.get(index)?;
        self.programs.get(index).map(|program| {
            program.get_or_init(|| {
                let typed = !*self.int_maps.get_or_init(|| artifact.uses_int_map());
                let program = Translator::new(
                    function,
                    artifact,
                    typed,
                    &self.constructors,
                    &self.field_records,
                )
                .translate();
                if self.shared.load(Ordering::Acquire) {
                    program.consts.share_across_threads();
                }
                program
            })
        })
    }

    /// Prepare the programs to be run from other threads: share the constants of those
    /// already translated, and of those translated from now on. Call it on the thread that
    /// has been running them, before other threads can reach them.
    pub fn share_across_threads(&self) {
        self.shared.store(true, Ordering::Release);
        for program in &self.programs {
            if let Some(program) = program.get() {
                program.consts.share_across_threads();
            }
        }
    }
}

impl RegisterProgram {
    /// Constants skip their boundary check here, and small integer results their digit
    /// check, so this form only runs under limits that could not refuse them.
    pub(super) fn usable_under(&self, limits: &VmLimits) -> bool {
        limits.max_integer_digits >= self.required_integer_digits
            && limits.max_text_bytes >= self.required_text_bytes
    }

    #[inline]
    pub(super) fn entry(&self, ip: usize) -> Option<u32> {
        match self.entries.get(ip) {
            Some(&pc) if pc != NO_ENTRY => Some(pc),
            _ => None,
        }
    }

    #[cfg(test)]
    pub(super) fn covers_instruction_ranges(&self) -> bool {
        self.code.iter().any(|instruction| instruction.fuel > 1)
    }

    #[cfg(test)]
    pub(super) fn has_kind(&self, name: &str) -> bool {
        self.code
            .iter()
            .any(|instruction| format!("{:?}", instruction.kind).starts_with(name))
    }

    #[cold]
    fn materialize(&self, recipe: u32, locals: &[Value], stack: &mut Vec<Value>) {
        let entries = &self.recipes[recipe as usize];
        let real = entries.iter().filter(|entry| entry.is_none()).count();
        let base = stack.len() - real;
        for (offset, entry) in entries.iter().enumerate() {
            if let Some(source) = entry {
                let value = match *source {
                    Src::Local(slot) => locals[slot as usize].clone(),
                    Src::Const(index) => self.consts[index as usize].clone(),
                    Src::Stack(_) => unreachable!("recipes only hold locals and constants"),
                };
                stack.insert(base + offset, value);
            }
        }
    }
}

/// Host operations that never touch the instruction budget, so a local fuel reservation can
/// stay in place across them. Everything else goes through the stack interpreter, which
/// returns its reservation first.
fn host_operation_spends_no_fuel(op: &Op) -> bool {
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
            | Op::JsonParse
            | Op::JsonInt
            | Op::JsonText
            | Op::JsonSetLocal(_)
            | Op::JsonPushLocal(_)
            | Op::FileNextLine
            | Op::CsvNext
            | Op::TextParseInt
            | Op::TextParseFloat
            | Op::TextCollapseWhitespace
            | Op::TimeParseTimestamp
            | Op::TimeFormatUtc
            | Op::TimeFormatUtcDate
            | Op::Xml(
                guion_model::XmlFunction::Next
                    | guion_model::XmlFunction::NextEvent
                    | guion_model::XmlFunction::Skip
            )
    )
}

/// A `Jump` to a forward `JumpIfFalse`: the position of the test and where it jumps.
fn jump_to_test(code: &[guion_model::Instruction], ip: usize) -> Option<(usize, usize)> {
    let Op::Jump(test) = code.get(ip)?.op else {
        return None;
    };
    let Op::JumpIfFalse(target) = code.get(test)?.op else {
        return None;
    };
    // Forward only, so no cancellation poll is skipped.
    (test > ip && target > test).then_some((test, target))
}

/// A `Const(Bool)` whose `Jump` is threaded: where it goes, the fuel of the instructions it
/// stands for, and how many original instructions after the `Const` it covers.
#[derive(Clone, Copy)]
struct Threaded {
    target: u32,
    fuel: u32,
    covered: usize,
}

/// `a or b` compiles to `a; JumpIfFalse(L1); Const(true); Jump(L2); L1: b; L2: JumpIfFalse(T)`,
/// and `a and b` to `a; JumpIfFalse(L1); b; Jump(L2); L1: Const(false); L2: JumpIfFalse(T)`.
/// A `Const` there knows what `L2` will decide, so it goes straight to its destination,
/// following chains of them; `b`'s own jump to `L2` becomes a branch (see `emit_test_jump`).
/// With no jump into `L2` left, `b` in an `or` branches on its own instead of meeting the
/// other path there.
fn thread_known_tests(
    code: &[guion_model::Instruction],
    is_leader: &[bool],
) -> Vec<Option<Threaded>> {
    let known_test = |ip: usize| -> Option<(usize, u32, usize)> {
        let Op::Const(Value::Bool(value)) = code.get(ip)?.op else {
            return None;
        };
        let (test, target, fuel, covered) = match code.get(ip + 1)?.op {
            Op::JumpIfFalse(target) if target > ip + 1 => (ip + 1, target, 2, 0),
            // Nothing else may enter the `Jump`, since it is skipped.
            Op::Jump(_) if !is_leader[ip + 1] => {
                let (test, target) = jump_to_test(code, ip + 1)?;
                (test, target, 3, 1)
            }
            _ => return None,
        };
        Some((if value { test + 1 } else { target }, fuel, covered))
    };
    (0..code.len())
        .map(|ip| {
            let (mut target, mut fuel, covered) = known_test(ip)?;
            while let Some((next, more, _)) = known_test(target) {
                target = next;
                fuel += more;
            }
            Some(Threaded {
                target: target as u32,
                fuel,
                covered,
            })
        })
        .collect()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Virtual {
    Deferred(Src),
    Real,
}

struct Translator<'a> {
    function: &'a guion_model::Function,
    artifact: &'a Artifact,
    functions: &'a [guion_model::Function],
    /// Whether the verifier's types are those of the artifact as it is: it has no
    /// `Map[Int, T]`.
    typed: bool,
    /// The function's locals whose every `Load` copies a value that is charged nothing (see
    /// `locals_copied_without_charge`): such a `Load` is left out of the charges.
    uncharged: Vec<bool>,
    /// Added to every local of the function: zero, or where an inlined callee's locals begin.
    base: u32,
    /// `Instr::inline` of what is emitted.
    inline: u32,
    inlines: Vec<Inline>,
    inlined_instructions: usize,
    extra_locals: u32,
    constructors: &'a [Option<Kind>],
    field_records: &'a [Vec<u32>],
    is_leader: Vec<bool>,
    threaded: Vec<Option<Threaded>>,
    code: Vec<Instr>,
    consts: Vec<Value>,
    charges: Vec<Src>,
    recipes: Vec<Vec<Option<Src>>>,
    /// The stack above the start of the current block. Anything below it is real.
    stack: Vec<Virtual>,
    /// The top `pending` entries are `Load`s and `Const`s no instruction has charged yet.
    pending: usize,
    pending_start: usize,
    required_integer_digits: usize,
    required_text_bytes: usize,
}

impl<'a> Translator<'a> {
    fn new(
        function: &'a guion_model::Function,
        artifact: &'a Artifact,
        typed: bool,
        constructors: &'a [Option<Kind>],
        field_records: &'a [Vec<u32>],
    ) -> Self {
        let functions = &artifact.functions[..];
        let uncharged = if typed {
            crate::verify::locals_copied_without_charge(function, artifact)
        } else {
            vec![false; function.local_count]
        };
        let code = &function.code;
        let mut is_leader = vec![false; code.len() + 1];
        for instruction in code {
            if let Op::Jump(target) | Op::JumpIfFalse(target) = &instruction.op {
                if let Some(leader) = is_leader.get_mut(*target) {
                    *leader = true;
                }
            }
        }
        let threaded = thread_known_tests(code, &is_leader);
        // Leaders again, with each jump landing where it now goes.
        is_leader.iter_mut().for_each(|leader| *leader = false);
        let mut lead = |target: usize| {
            if let Some(leader) = is_leader.get_mut(target) {
                *leader = true;
            }
        };
        for (ip, instruction) in code.iter().enumerate() {
            if let Some(threaded) = threaded[ip] {
                lead(threaded.target as usize);
            }
            let skipped = ip
                .checked_sub(1)
                .and_then(|before| threaded[before])
                .is_some_and(|threaded| threaded.covered == 1);
            match instruction.op {
                _ if skipped => {}
                Op::Jump(target) => match jump_to_test(code, ip) {
                    Some((test, target)) => {
                        lead(test + 1);
                        lead(target);
                    }
                    None => lead(target),
                },
                Op::JumpIfFalse(target) => lead(target),
                _ => {}
            }
        }
        Self {
            function,
            artifact,
            functions,
            typed,
            uncharged,
            base: 0,
            inline: 0,
            inlines: Vec::new(),
            inlined_instructions: 0,
            extra_locals: 0,
            constructors,
            field_records,
            is_leader,
            threaded,
            code: Vec::new(),
            consts: Vec::new(),
            charges: Vec::new(),
            recipes: vec![Vec::new()],
            stack: Vec::new(),
            pending: 0,
            pending_start: 0,
            required_integer_digits: 19,
            required_text_bytes: 0,
        }
    }

    /// The register of one of the function's locals.
    fn local(&self, slot: usize) -> u32 {
        slot as u32 + self.base
    }

    /// The callee of a call that is translated in place: a small function that is not this
    /// one. A callee's own calls are left as calls, so recursion never unfolds.
    fn inline_candidate(
        &self,
        target: usize,
        arguments: usize,
    ) -> Option<&'a guion_model::Function> {
        if self.inline != 0 {
            return None;
        }
        let callee = self.functions.get(target)?;
        let fits = !std::ptr::eq(callee, self.function)
            && callee.parameters.len() == arguments
            && callee.local_count >= arguments
            && callee.local_count <= INLINE_MAX_LOCALS
            && callee.code.len() <= INLINE_MAX_INSTRUCTIONS
            && self.inlined_instructions + callee.code.len() <= INLINE_BUDGET
            && forwarded_host_operation(callee).is_none();
        fits.then_some(callee)
    }

    /// Translate the call at `ip` and its callee's body in place.
    fn emit_inlined_call(
        &mut self,
        ip: usize,
        target: usize,
        callee: &'a guion_model::Function,
        arguments: usize,
    ) {
        // The arguments become real, each `Load` charged as the plain instruction charges it.
        self.realize_all(ip);
        let after = match self.op_at(ip + 1) {
            Some(Op::Store(slot)) => AfterCall::Store(self.local(*slot)),
            Some(Op::Return) => AfterCall::Return,
            _ => AfterCall::Nothing,
        };
        let inline = self.inlines.len() as u32 + 1;
        let base = self.function.local_count as u32;
        let charges = self.charges.len() as u32;
        self.code.push(Instr {
            kind: Kind::InlineEnter { inline },
            a: Src::Stack(0),
            b: Src::Stack(0),
            c: Src::Stack(0),
            dest: Dest::Local(u32::MAX),
            start: ip as u32,
            fuel: 1,
            pops: arguments as u32,
            charges_start: charges,
            charges_end: charges,
            recipe: NO_RECIPE,
            inline: 0,
        });
        let offset = self.code.len() as u32;
        let mut body = Translator::new(
            callee,
            self.artifact,
            self.typed,
            self.constructors,
            self.field_records,
        );
        body.base = base;
        body.inline = inline;
        body.consts = std::mem::take(&mut self.consts);
        body.charges = std::mem::take(&mut self.charges);
        body.recipes = std::mem::take(&mut self.recipes);
        body.required_integer_digits = self.required_integer_digits;
        body.required_text_bytes = self.required_text_bytes;
        let length = callee.code.len();
        body.translate_all(length);
        body.resolve_targets(length);
        self.consts = body.consts;
        self.charges = body.charges;
        self.recipes = body.recipes;
        self.required_integer_digits = body.required_integer_digits;
        self.required_text_bytes = body.required_text_bytes;
        for mut instruction in body.code {
            if let Kind::Jump { target, .. } = &mut instruction.kind {
                if *target != NO_ENTRY {
                    *target += offset;
                }
            }
            if let Dest::Branch { target, .. } = &mut instruction.dest {
                if *target != NO_ENTRY {
                    *target += offset;
                }
            }
            self.code.push(instruction);
        }
        self.inlines.push(Inline {
            function: target as u32,
            base,
            locals: callee.local_count as u32,
            arguments: arguments as u32,
            call_ip: ip as u32,
            join: self.code.len() as u32,
            after,
        });
        self.inlined_instructions += length;
        self.extra_locals = self.extra_locals.max(callee.local_count as u32);
        self.stack.clear();
        self.stack.push(Virtual::Real);
    }

    fn nested_record(&self, record: usize, field: usize) -> u32 {
        self.field_records
            .get(record)
            .and_then(|fields| fields.get(field))
            .copied()
            .unwrap_or(NO_RECORD)
    }

    fn op_at(&self, ip: usize) -> Option<&'a Op> {
        self.function
            .code
            .get(ip)
            .map(|instruction| &instruction.op)
    }

    /// The next instruction, if control can only reach it from here.
    fn follower(&self, ip: usize) -> Option<&'a Op> {
        if self.is_leader.get(ip).copied().unwrap_or(true) {
            None
        } else {
            self.op_at(ip)
        }
    }

    fn deferred_anywhere(&self) -> bool {
        self.stack
            .iter()
            .any(|entry| matches!(entry, Virtual::Deferred(_)))
    }

    fn holds_local(&self, slot: u32) -> bool {
        self.stack.contains(&Virtual::Deferred(Src::Local(slot)))
    }

    /// The recipe for the stack below the pending entries.
    fn recipe(&mut self) -> u32 {
        let settled = &self.stack[..self.stack.len() - self.pending];
        if !settled
            .iter()
            .any(|entry| matches!(entry, Virtual::Deferred(_)))
        {
            return NO_RECIPE;
        }
        let entries = settled
            .iter()
            .map(|entry| match entry {
                Virtual::Deferred(source) => Some(*source),
                Virtual::Real => None,
            })
            .collect();
        self.recipes.push(entries);
        (self.recipes.len() - 1) as u32
    }

    fn start_at(&self, ip: usize) -> usize {
        if self.pending > 0 {
            self.pending_start
        } else {
            ip
        }
    }

    /// The pending `Load`s and `Const`s as the instruction's charges. A constant is a scalar or a
    /// text (see `const_index`), whose clone is charged nothing, so only a `Host`, which also
    /// pushes its charges as operands, keeps them (`keep_consts`).
    fn take_pending_charges(&mut self, keep_consts: bool) -> (u32, u32) {
        let charges_start = self.charges.len() as u32;
        let first = self.stack.len() - self.pending;
        for entry in &self.stack[first..] {
            if let Virtual::Deferred(source) = entry {
                if keep_consts || self.is_charged(*source) {
                    self.charges.push(*source);
                }
            }
        }
        (charges_start, self.charges.len() as u32)
    }

    /// Whether copying `source` can be charged anything. A constant is a scalar or a text,
    /// and some locals only ever hold values that are copied for nothing.
    fn is_charged(&self, source: Src) -> bool {
        match source {
            Src::Const(_) => false,
            Src::Local(index) => !index
                .checked_sub(self.base)
                .and_then(|slot| self.uncharged.get(slot as usize))
                .is_some_and(|uncharged| *uncharged),
            Src::Stack(_) => true,
        }
    }

    fn push_deferred(&mut self, source: Src, ip: usize) {
        if self.pending == 0 {
            self.pending_start = ip;
        }
        self.pending += 1;
        self.stack.push(Virtual::Deferred(source));
    }

    fn const_index(&mut self, value: &Value) -> Option<u32> {
        match value {
            Value::Int(int) => {
                self.required_integer_digits = self.required_integer_digits.max(int.digit_count());
            }
            Value::Text(text) => {
                self.required_text_bytes = self.required_text_bytes.max(text.len());
            }
            Value::Bool(_) | Value::Float64(_) | Value::Unit | Value::OptionNone => {}
            _ => return None,
        }
        self.consts.push(value.clone());
        Some((self.consts.len() - 1) as u32)
    }

    /// Emit an instruction taking `arguments` operands. `folded` more original instructions
    /// are covered by `dest`.
    fn emit(&mut self, kind: Kind, arguments: usize, ip: usize, dest: Dest, folded: u32) {
        let recipe = self.recipe();
        let start = self.start_at(ip) as u32;
        let (charges_start, charges_end) = self.take_pending_charges(false);
        let fuel = self.pending as u32 + 1 + folded;
        self.pending = 0;
        let mut operands = [Src::Stack(0); 3];
        let mut pops = 0;
        for position in (0..arguments).rev() {
            operands[position] = match self.stack.pop() {
                Some(Virtual::Deferred(source)) => source,
                Some(Virtual::Real) | None => {
                    pops += 1;
                    Src::Stack(pops - 1)
                }
            };
        }
        if dest == Dest::Push {
            self.stack.push(Virtual::Real);
        }
        self.code.push(Instr {
            kind,
            a: operands[0],
            b: operands[1],
            c: operands[2],
            dest,
            start,
            fuel,
            pops,
            charges_start,
            charges_end,
            recipe,
            inline: self.inline,
        });
    }

    /// Emit an instruction whose value is used by what follows, folding that when possible.
    /// Returns how many original instructions after `ip` it covered.
    fn emit_value(&mut self, kind: Kind, arguments: usize, ip: usize) -> usize {
        self.emit_chain(kind, arguments, ip, 0)
    }

    /// As `emit_value`, for an instruction that also stands for the `chained` after `ip`.
    fn emit_chain(&mut self, kind: Kind, arguments: usize, ip: usize, chained: u32) -> usize {
        let remaining = self.stack.len().saturating_sub(arguments);
        let next = ip + chained as usize + 1;
        let store = match self.follower(next) {
            Some(Op::Store(slot))
                if !self.stack[..remaining]
                    .contains(&Virtual::Deferred(Src::Local(self.local(*slot)))) =>
            {
                Some(self.local(*slot))
            }
            _ => None,
        };
        if let Some(slot) = store {
            self.emit(kind, arguments, ip, Dest::Local(slot), chained + 1);
            return chained as usize + 1;
        }
        self.emit(kind, arguments, ip, Dest::Push, chained);
        chained as usize
    }

    /// As `emit_value`, for a `Bool` result that a conditional jump may consume directly.
    fn emit_bool(&mut self, kind: Kind, arguments: usize, ip: usize) -> usize {
        self.emit_bool_chain(kind, arguments, ip, 0)
    }

    /// As `emit_bool`, for an instruction that also stands for the `chained` after `ip`.
    fn emit_bool_chain(
        &mut self,
        kind: Kind,
        arguments: usize,
        ip: usize,
        chained: usize,
    ) -> usize {
        let remaining = self.stack.len().saturating_sub(arguments);
        let settled = !self.stack[..remaining]
            .iter()
            .any(|entry| matches!(entry, Virtual::Deferred(_)));
        let last = ip + chained;
        if settled {
            let branch = match (self.follower(last + 1), self.follower(last + 2)) {
                (Some(Op::JumpIfFalse(target)), _) => Some((*target, false, last + 1, 1)),
                (Some(Op::Not), Some(Op::JumpIfFalse(target))) => {
                    Some((*target, true, last + 2, 2))
                }
                _ => None,
            };
            if let Some((target, jump_when, jump_ip, folded)) = branch {
                let dest = Dest::Branch {
                    target: target as u32,
                    jump_when,
                    backward: target <= jump_ip,
                };
                self.emit(kind, arguments, ip, dest, (chained + folded) as u32);
                return chained + folded;
            }
            let code = &self.function.code;
            let test = match (self.follower(last + 1), self.follower(last + 2)) {
                (Some(Op::Jump(_)), _) => jump_to_test(code, last + 1).map(|test| (test, false, 1)),
                (Some(Op::Not), Some(Op::Jump(_))) => {
                    jump_to_test(code, last + 2).map(|test| (test, true, 2))
                }
                _ => None,
            };
            if let Some(((test, target), jump_when, covered)) = test {
                let covered = chained + covered;
                self.emit_test_jump(kind, arguments, ip, test, target, jump_when, covered);
                return covered;
            }
        }
        self.emit_chain(kind, arguments, ip, chained as u32)
    }

    /// A `Bool` result whose next `Jump` goes to a `JumpIfFalse`: branch on it here, then go
    /// on after the test. Both ways spend the fuel of the `Jump` and the test.
    #[allow(clippy::too_many_arguments)]
    fn emit_test_jump(
        &mut self,
        kind: Kind,
        arguments: usize,
        ip: usize,
        test: usize,
        target: usize,
        jump_when: bool,
        covered: usize,
    ) {
        let dest = Dest::Branch {
            target: target as u32,
            jump_when,
            backward: false,
        };
        self.emit(kind, arguments, ip, dest, covered as u32 + 1);
        let start = self.code.last().map_or(ip as u32, |branch| branch.start);
        let charges = self.charges.len() as u32;
        // No fuel, and the branch's start, so it is never where the stack interpreter enters.
        self.code.push(Instr {
            kind: Kind::Jump {
                target: (test + 1) as u32,
                backward: false,
            },
            a: Src::Stack(0),
            b: Src::Stack(0),
            c: Src::Stack(0),
            dest: Dest::Local(u32::MAX),
            start,
            fuel: 0,
            pops: 0,
            charges_start: charges,
            charges_end: charges,
            recipe: NO_RECIPE,
            inline: self.inline,
        });
    }

    /// Make the virtual stack real, so the current position is a clean boundary.
    fn realize_all(&mut self, ip: usize) {
        let pending = self.pending;
        let first_pending = self.stack.len() - pending;
        let start = self.start_at(ip);
        let recipe = self.recipe();
        if recipe != NO_RECIPE {
            self.code.push(Instr {
                kind: Kind::Materialize,
                a: Src::Stack(0),
                b: Src::Stack(0),
                c: Src::Stack(0),
                dest: Dest::Push,
                start: start as u32,
                fuel: 0,
                pops: 0,
                charges_start: 0,
                charges_end: 0,
                recipe,
                inline: self.inline,
            });
        }
        for offset in 0..pending {
            let Virtual::Deferred(source) = self.stack[first_pending + offset] else {
                unreachable!("pending entries are always deferred");
            };
            let charges_start = self.charges.len() as u32;
            // Some clones are charged nothing (see `is_charged`).
            if self.is_charged(source) {
                self.charges.push(source);
            }
            let charges_end = self.charges.len() as u32;
            self.code.push(Instr {
                kind: Kind::Move,
                a: source,
                b: Src::Stack(0),
                c: Src::Stack(0),
                dest: Dest::Push,
                start: (start + offset) as u32,
                fuel: 1,
                pops: 0,
                charges_start,
                charges_end,
                recipe: NO_RECIPE,
                inline: self.inline,
            });
        }
        self.pending = 0;
        self.stack.clear();
    }

    /// Run a host operation here. It leaves an unknown number of values, all of them real.
    fn emit_host(&mut self, op: &Op, ip: usize) {
        let start = self.start_at(ip) as u32;
        let recipe = self.recipe();
        if recipe != NO_RECIPE {
            self.code.push(Instr {
                kind: Kind::Materialize,
                a: Src::Stack(0),
                b: Src::Stack(0),
                c: Src::Stack(0),
                dest: Dest::Push,
                start,
                fuel: 0,
                pops: 0,
                charges_start: 0,
                charges_end: 0,
                recipe,
                inline: self.inline,
            });
        }
        let (charges_start, charges_end) = self.take_pending_charges(true);
        let fuel = self.pending as u32 + 1;
        self.pending = 0;
        self.stack.clear();
        self.code.push(Instr {
            kind: Kind::Host {
                op_ip: ip as u32,
                check_result: host_result_needs_limit_check(op),
            },
            a: Src::Stack(0),
            b: Src::Stack(0),
            c: Src::Stack(0),
            dest: Dest::Push,
            start,
            fuel,
            pops: 0,
            charges_start,
            charges_end,
            recipe: NO_RECIPE,
            inline: self.inline,
        });
    }

    /// Leave this position to the stack interpreter.
    fn emit_exit(&mut self, ip: usize) {
        let recipe = self.recipe();
        let start = self.start_at(ip) as u32;
        self.pending = 0;
        self.stack.clear();
        self.code.push(Instr {
            kind: Kind::Exit,
            a: Src::Stack(0),
            b: Src::Stack(0),
            c: Src::Stack(0),
            dest: Dest::Push,
            start,
            fuel: 0,
            pops: 0,
            charges_start: 0,
            charges_end: 0,
            recipe,
            inline: self.inline,
        });
    }

    /// Fold the `Index`, optional `Unwrap` and `Add` that computed the value of the
    /// `MapSetLocal` just emitted into it, when they read the same map and key.
    fn fuse_map_add(&mut self) {
        let length = self.code.len();
        let Some(&set) = self.code.last() else { return };
        let Some(&add) = length.checked_sub(2).map(|at| &self.code[at]) else {
            return;
        };
        if add.kind != Kind::Add || add.dest != Dest::Push || set.c != Src::Stack(0) {
            return;
        }
        let (first, addend, unwrap) = match (add.a, add.b, add.pops) {
            (Src::Stack(0), addend @ (Src::Local(_) | Src::Const(_)), 1) => {
                (length - 3, addend, false)
            }
            (Src::Stack(1), Src::Stack(0), 2) => {
                let Some(&produce) = length.checked_sub(3).map(|at| &self.code[at]) else {
                    return;
                };
                if produce.kind != Kind::Unwrap
                    || produce.dest != Dest::Push
                    || matches!(produce.a, Src::Stack(_))
                {
                    return;
                }
                (length - 4, produce.a, true)
            }
            _ => return,
        };
        let Some(&index) = self.code.get(first) else {
            return;
        };
        let fused = &self.code[first..];
        let contiguous = fused
            .windows(2)
            .all(|pair| pair[0].charges_end == pair[1].charges_start);
        if index.kind != Kind::Index
            || index.dest != Dest::Push
            || index.a != set.a
            || index.b != set.b
            || matches!(set.b, Src::Stack(_))
            || !contiguous
        {
            return;
        }
        let fuel = fused.iter().map(|instruction| instruction.fuel).sum();
        self.code.truncate(first);
        self.code.push(Instr {
            kind: Kind::MapAddLocal { unwrap },
            a: set.a,
            b: set.b,
            c: addend,
            dest: set.dest,
            start: index.start,
            fuel,
            pops: 0,
            charges_start: index.charges_start,
            charges_end: set.charges_end,
            recipe: index.recipe,
            inline: self.inline,
        });
    }

    fn translate(mut self) -> RegisterProgram {
        let length = self.function.code.len();
        self.translate_all(length);
        self.finish(length)
    }

    fn translate_all(&mut self, length: usize) {
        let mut ip = 0;
        while ip < length {
            if self.is_leader[ip] {
                self.realize_all(ip);
            }
            let covered = self.translate_one(ip);
            ip += 1 + covered;
        }
        self.realize_all(length);
        self.emit_exit(length);
    }

    fn translate_one(&mut self, ip: usize) -> usize {
        let code = &self.function.code;
        match &code[ip].op {
            Op::Load(slot) => {
                self.push_deferred(Src::Local(self.local(*slot)), ip);
                0
            }
            Op::Const(_) if self.threaded[ip].is_some() => {
                let Some(threaded) = self.threaded[ip] else {
                    unreachable!("checked by the guard")
                };
                self.realize_all(ip);
                let kind = Kind::Jump {
                    target: threaded.target,
                    backward: false,
                };
                self.emit(kind, 0, ip, Dest::Local(u32::MAX), threaded.fuel - 1);
                // A test this falls into that nothing else now enters needs no register form.
                if threaded.covered == 0 && !self.is_leader[ip + 1] {
                    1
                } else {
                    threaded.covered
                }
            }
            Op::Const(value) => {
                match self.const_index(value) {
                    Some(index) => self.push_deferred(Src::Const(index), ip),
                    None => self.emit_exit(ip),
                }
                0
            }
            Op::Store(slot) => {
                let slot = self.local(*slot);
                let top = self.stack.pop();
                let held_below = self.holds_local(slot);
                if let Some(top) = top {
                    self.stack.push(top);
                }
                if held_below {
                    self.realize_all(ip);
                }
                self.emit(Kind::Move, 1, ip, Dest::Local(slot), 0);
                0
            }
            Op::Pop => {
                self.emit(Kind::Pop, 1, ip, Dest::Local(u32::MAX), 0);
                0
            }
            Op::MakeNone => {
                let index = self.const_index(&Value::OptionNone);
                match index {
                    Some(index) => self.push_deferred(Src::Const(index), ip),
                    None => self.emit_exit(ip),
                }
                0
            }
            Op::MakeOk => self.emit_value(Kind::MakeOk, 1, ip),
            Op::MakeErr => self.emit_value(Kind::MakeErr, 1, ip),
            Op::MakeSome => self.emit_value(Kind::MakeSome, 1, ip),
            Op::MakeRecord(record, count) => {
                self.realize_all(ip);
                let kind = Kind::MakeRecord {
                    record: *record as u32,
                    count: *count as u32,
                };
                let covered = self.emit_value(kind, 0, ip);
                if let Some(last) = self.code.last_mut() {
                    last.pops = *count as u32;
                }
                covered
            }
            Op::Add => {
                // `set s = s + piece` appends in place when the `Store` follows directly, which
                // the stack interpreter does; a `Store` this form cannot fold leaves to it.
                if let Some(Op::Store(slot)) = self.op_at(ip + 1) {
                    let remaining = self.stack.len().saturating_sub(2);
                    if self.is_leader[ip + 1]
                        || self.stack[..remaining]
                            .contains(&Virtual::Deferred(Src::Local(self.local(*slot))))
                    {
                        self.emit_exit(ip);
                        return 0;
                    }
                }
                if matches!(self.op_at(ip + 1), Some(Op::Return)) {
                    return self.emit_value(Kind::AddBeforeReturn, 2, ip);
                }
                self.emit_value(Kind::Add, 2, ip)
            }
            Op::Subtract => self.emit_value(Kind::Subtract, 2, ip),
            Op::Multiply => self.emit_value(Kind::Multiply, 2, ip),
            Op::IntegerDivide => self.emit_value(Kind::IntegerDivide, 2, ip),
            Op::FloorDivide => self.emit_value(Kind::FloorDivide, 2, ip),
            Op::Remainder => self.emit_value(Kind::Remainder, 2, ip),
            Op::Index => match self.follower(ip + 1) {
                Some(Op::TextParseInt) => self.emit_chain(Kind::IndexParseInt, 2, ip, 1),
                _ => self.emit_value(Kind::Index, 2, ip),
            },
            Op::TextParseInt => self.emit_value(Kind::ParseInt, 1, ip),
            Op::Length => self.emit_value(Kind::Length, 1, ip),
            Op::TextTrim => self.emit_value(Kind::TextTrim, 1, ip),
            Op::TextSplit => self.emit_value(Kind::TextSplit, 2, ip),
            Op::TextSlice => self.emit_value(Kind::TextSlice, 3, ip),
            Op::TextFind => self.emit_value(Kind::TextFind, 3, ip),
            Op::ListPushLocal(slot) => {
                let slot = self.local(*slot);
                let top = self.stack.pop();
                let held_below = self.holds_local(slot);
                if let Some(top) = top {
                    self.stack.push(top);
                }
                if held_below {
                    self.realize_all(ip);
                }
                self.emit(Kind::ListPush { slot }, 1, ip, Dest::Local(u32::MAX), 0);
                0
            }
            Op::ListSetLocal(slot) => {
                let slot = self.local(*slot);
                let value = self.stack.pop();
                let index = self.stack.pop();
                let held_below = self.holds_local(slot);
                for operand in [index, value].into_iter().flatten() {
                    self.stack.push(operand);
                }
                if held_below {
                    self.realize_all(ip);
                }
                self.emit(Kind::ListSet { slot }, 2, ip, Dest::Local(u32::MAX), 0);
                0
            }
            Op::Negate => self.emit_value(Kind::Negate, 1, ip),
            Op::TryResult => self.emit_value(Kind::TryOk, 1, ip),
            Op::Unwrap => match self.follower(ip + 1) {
                Some(Op::JsonTryInt) => self.emit_chain(Kind::UnwrapJsonInt, 1, ip, 1),
                Some(Op::JsonTryText) => self.emit_chain(Kind::UnwrapJsonText, 1, ip, 1),
                Some(Op::GetField(record, field)) => self.emit_chain(
                    Kind::UnwrapGetField {
                        record: *record as u32,
                        field: *field as u32,
                        nested: self.nested_record(*record, *field),
                    },
                    1,
                    ip,
                    1,
                ),
                _ => self.emit_value(Kind::Unwrap, 1, ip),
            },
            Op::JsonTryGet => match (self.follower(ip + 1), self.follower(ip + 2)) {
                (Some(Op::Unwrap), Some(Op::JsonTryInt)) => {
                    self.emit_chain(Kind::JsonGetInt, 2, ip, 2)
                }
                (Some(Op::Unwrap), Some(Op::JsonTryText)) => {
                    self.emit_chain(Kind::JsonGetText, 2, ip, 2)
                }
                _ => self.emit_value(Kind::JsonGet, 2, ip),
            },
            Op::GetField(record, field) => {
                let (record, field) = (*record as u32, *field as u32);
                let nested = self.nested_record(record as usize, field as usize);
                match self.follower(ip + 1) {
                    Some(test @ (Op::IsSome | Op::IsOk)) => self.emit_bool_chain(
                        Kind::GetFieldIs {
                            record,
                            field,
                            nested,
                            some: matches!(test, Op::IsSome),
                        },
                        1,
                        ip,
                        1,
                    ),
                    Some(Op::Unwrap) => self.emit_chain(
                        Kind::GetFieldUnwrap {
                            record,
                            field,
                            nested,
                        },
                        1,
                        ip,
                        1,
                    ),
                    _ => self.emit_value(
                        Kind::GetField {
                            record,
                            field,
                            nested,
                        },
                        1,
                        ip,
                    ),
                }
            }
            Op::JsonTryGetInt => self.emit_value(Kind::JsonGetInt, 2, ip),
            Op::JsonTryGetText => self.emit_value(Kind::JsonGetText, 2, ip),
            Op::NumberToText => self.emit_value(Kind::NumberToText, 1, ip),
            Op::Not => self.emit_bool(Kind::Not, 1, ip),
            Op::IsOk => self.emit_bool(Kind::IsOk, 1, ip),
            Op::IsSome => self.emit_bool(Kind::IsSome, 1, ip),
            Op::MapHas => self.emit_bool(Kind::MapHas, 2, ip),
            Op::Equal => self.emit_bool(Kind::Equal, 2, ip),
            Op::NotEqual => self.emit_bool(Kind::NotEqual, 2, ip),
            Op::Less => self.emit_bool(Kind::Less, 2, ip),
            Op::LessEqual => self.emit_bool(Kind::LessEqual, 2, ip),
            Op::Greater => self.emit_bool(Kind::Greater, 2, ip),
            Op::GreaterEqual => self.emit_bool(Kind::GreaterEqual, 2, ip),
            Op::AssertValues => {
                // Pushes nothing: the destination is never written.
                self.emit(Kind::AssertValues, 3, ip, Dest::Local(u32::MAX), 0);
                0
            }
            Op::MapSet if matches!(self.op_at(ip + 1), Some(Op::Return)) => {
                // The map must be a local that is not also the key, the value, or waiting
                // further down.
                let map = match self.stack.len().checked_sub(3).map(|at| self.stack[at]) {
                    Some(map @ Virtual::Deferred(Src::Local(_))) => map,
                    _ => {
                        self.emit_exit(ip);
                        return 0;
                    }
                };
                if self.stack.iter().filter(|entry| **entry == map).count() != 1 {
                    self.emit_exit(ip);
                    return 0;
                }
                self.emit(Kind::MapSetBeforeReturn, 3, ip, Dest::Push, 0);
                0
            }
            Op::MapSet => {
                let store = match self.follower(ip + 1) {
                    Some(Op::Store(slot)) => self.local(*slot),
                    _ => {
                        self.emit_exit(ip);
                        return 0;
                    }
                };
                let map_position = self.stack.len().checked_sub(3);
                // The map must not also be the key, the value, or waiting further down.
                let map_uses = self
                    .stack
                    .iter()
                    .filter(|entry| **entry == Virtual::Deferred(Src::Local(store)))
                    .count();
                let eligible = map_uses == 1
                    && map_position.is_some_and(|position| {
                        self.stack[position] == Virtual::Deferred(Src::Local(store))
                    });
                if !eligible {
                    self.emit_exit(ip);
                    return 0;
                }
                self.emit(Kind::MapSetLocal, 3, ip, Dest::Local(store), 1);
                self.fuse_map_add();
                1
            }
            Op::Jump(target) => {
                let target = *target;
                self.realize_all(ip);
                if let Some((test, target)) = jump_to_test(code, ip) {
                    self.emit_test_jump(Kind::Truth, 1, ip, test, target, false, 0);
                    return 0;
                }
                self.emit(
                    Kind::Jump {
                        target: target as u32,
                        backward: target <= ip,
                    },
                    0,
                    ip,
                    Dest::Local(u32::MAX),
                    0,
                );
                0
            }
            Op::JumpIfFalse(target) => {
                let target = *target;
                let top = self.stack.pop();
                let settled = !self.deferred_anywhere();
                if let Some(top) = top {
                    self.stack.push(top);
                }
                if !settled {
                    self.realize_all(ip);
                }
                self.emit(
                    Kind::Truth,
                    1,
                    ip,
                    Dest::Branch {
                        target: target as u32,
                        jump_when: false,
                        backward: target <= ip,
                    },
                    0,
                );
                0
            }
            Op::Call(target, arguments) => {
                match self.constructors.get(*target).copied().flatten() {
                    Some(Kind::CallSome) => {
                        self.realize_all(ip);
                        // The call, and the callee's `Load`, `MakeSome` and `Return`.
                        self.emit(Kind::CallSome, 1, ip, Dest::Push, 3);
                    }
                    Some(Kind::CallNone) => {
                        self.realize_all(ip);
                        // The call, and the callee's `MakeNone` and `Return`.
                        self.emit(Kind::CallNone, 0, ip, Dest::Push, 2);
                    }
                    _ => match self.inline_candidate(*target, *arguments) {
                        Some(callee) => self.emit_inlined_call(ip, *target, callee, *arguments),
                        None => self.emit_exit(ip),
                    },
                }
                0
            }
            Op::Return if self.inline != 0 => {
                self.emit(Kind::InlineReturn, 1, ip, Dest::Push, 0);
                0
            }
            // These update one of the frame's locals by its own number, which an inlined
            // callee's locals do not have.
            Op::JsonSetLocal(_) | Op::JsonPushLocal(_) if self.inline != 0 => {
                self.emit_exit(ip);
                0
            }
            op if host_operation_spends_no_fuel(op) => {
                self.emit_host(op, ip);
                0
            }
            _ => {
                self.emit_exit(ip);
                0
            }
        }
    }

    /// Point every jump of the function's own instructions at the instruction that stands for
    /// its target. Returns, for each original position, the instruction to enter at.
    fn resolve_targets(&mut self, length: usize) -> Vec<u32> {
        let own = self.inline;
        let mut clean = vec![NO_ENTRY; length + 1];
        let mut claimed = vec![false; length + 1];
        for (pc, instruction) in self.code.iter().enumerate() {
            // An inlined callee's instructions count in its own code and are never entered.
            if instruction.inline != own {
                continue;
            }
            let start = instruction.start as usize;
            // The first instruction at a start owns it. If it cannot be entered (it needs the
            // stack rebuilt), nothing after it with the same start may be either: that is the
            // zero-fuel jump `emit_test_jump` puts after its branch, which stands for no
            // original instruction, and entering there would skip the branch's test.
            // A `Materialize` only makes deferred operands real, which they already are when
            // the stack interpreter hands back, so it neither owns its start nor blocks it.
            if claimed[start] || instruction.kind == Kind::Materialize {
                continue;
            }
            claimed[start] = true;
            if instruction.recipe == NO_RECIPE {
                clean[start] = pc as u32;
            }
        }
        let resolve = |target: u32| clean.get(target as usize).copied().unwrap_or(NO_ENTRY);
        for instruction in &mut self.code {
            if instruction.inline != own {
                continue;
            }
            if let Kind::Jump { target, .. } = &mut instruction.kind {
                *target = resolve(*target);
            }
            if let Dest::Branch { target, .. } = &mut instruction.dest {
                *target = resolve(*target);
            }
        }
        clean
    }

    fn finish(mut self, length: usize) -> RegisterProgram {
        let clean = self.resolve_targets(length);
        // Entering only to leave at once would cost more than never entering.
        let entries: Vec<u32> = clean
            .iter()
            .map(|&pc| match self.code.get(pc as usize) {
                Some(instruction) if instruction.kind != Kind::Exit => pc,
                _ => NO_ENTRY,
            })
            .collect();
        RegisterProgram {
            code: self.code,
            entries,
            consts: self.consts,
            charges: self.charges,
            recipes: self.recipes,
            left: LeaveScores::new(self.inlines.len()),
            inlines: self.inlines,
            locals: self.function.local_count as u32 + self.extra_locals,
            required_integer_digits: self.required_integer_digits,
            required_text_bytes: self.required_text_bytes,
        }
    }
}

pub(super) struct RegisterExit {
    pub ip: usize,
    pub poll_cancellation: bool,
    /// What an inlined callee, run in its own frame, stopped at instead of returning: a call or
    /// a host call for the frame loop. The caller's frame is then past its `Call`.
    pub step: Option<Box<VmStep>>,
}

pub(super) struct RegisterRun<'a, 'fuel, H: VmHost> {
    pub host: &'a mut H,
    pub artifact: &'a Artifact,
    pub function: &'a guion_model::Function,
    pub locals: &'a mut Vec<Value>,
    pub stack: &'a mut Vec<Value>,
    pub fuel: &'a mut InstructionFuel<'fuel>,
    pub budget: &'a Arc<Budget>,
    pub limits: &'a VmLimits,
    pub depth: usize,
    pub shared: &'a VmRunShared<'a>,
    pub pool: &'a mut VmVecPool,
    pub nest: usize,
}

/// Leave an inlined callee for the stack interpreter: build the frame the callee would have at
/// `ip` from its locals and its part of the stack, and run it to its return. `Ok(None)` leaves
/// the returned value on the caller's stack.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn leave_inlined<H: VmHost>(
    host: &mut H,
    call: &Inline,
    ip: usize,
    span: Span,
    stack_base: usize,
    locals: &mut [Value],
    stack: &mut Vec<Value>,
    fuel: &mut InstructionFuel<'_>,
    budget: &Arc<Budget>,
    shared: &VmRunShared<'_>,
    pool: &mut VmVecPool,
    depth: usize,
    nest: usize,
) -> Result<Option<Box<VmStep>>, RuntimeError> {
    #[cfg(debug_assertions)]
    INLINE_COUNTS[1].fetch_add(1, Ordering::Relaxed);
    let callee_stack = stack.split_off(stack_base);
    let first = call.base as usize;
    let count = call.locals as usize;
    let mut callee_locals = pool.take(count);
    callee_locals.extend(
        locals[first..first + count]
            .iter_mut()
            .map(|local| std::mem::replace(local, Value::Unit)),
    );
    let frame = VmFrame {
        function_index: call.function as usize,
        depth: depth.saturating_add(1),
        call_site: Some(span),
        locals: callee_locals,
        stack: callee_stack,
        ip,
        labels: None,
    };
    // This form only runs unprofiled, and never where labels are followed.
    match execute_vm_frame_with_forwarders::<false, false, H>(
        host,
        frame,
        budget,
        shared,
        pool,
        fuel,
        nest + 1,
    ) {
        Ok(VmStep::Return(value)) => {
            stack.push(value);
            Ok(None)
        }
        Ok(step) => Ok(Some(Box::new(step))),
        Err(mut error) => {
            error.trace.push(span);
            Err(error)
        }
    }
}

/// `value_matches_shallow(item, ty, records)`, with the common answers inline. `nested` is the
/// definition named by `ty` when `ty` is a record type: a record value made by the program shares
/// that definition's name, and record names are unique in a verified artifact, so the same
/// allocation means the same name and the same definition the full check would find.
#[inline(always)]
fn field_matches(
    item: &Value,
    ty: &Type,
    nested: u32,
    records: &[guion_model::RecordDefinition],
) -> bool {
    match item {
        Value::Record(name, fields) if nested != NO_RECORD => {
            if let Some(definition) = records.get(nested as usize) {
                if guion_model::RecordName::ptr_eq(name, &definition.name) {
                    return fields.len() == definition.fields.len();
                }
            }
        }
        Value::Int(_) => return matches!(ty, Type::Int),
        Value::Text(_) => return matches!(ty, Type::Text),
        Value::Bool(_) => return matches!(ty, Type::Bool),
        _ => {}
    }
    value_matches_shallow(item, ty, records)
}

/// `left == right`, with the common pairs inline: small integers, and texts, which share an
/// allocation when both come from one constant or one value.
#[inline(always)]
fn values_equal(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Int(l), Value::Int(r)) => match (l.small(), r.small()) {
            (Some(l), Some(r)) => l == r,
            _ => l == r,
        },
        (Value::Text(l), Value::Text(r)) => {
            SharedText::ptr_eq(l, r) || (l.len() == r.len() && l.as_bytes() == r.as_bytes())
        }
        (Value::Bool(l), Value::Bool(r)) => l == r,
        _ => left == right,
    }
}

/// An Int operation whose operands or result lie beyond i64, computed as the stack interpreter
/// computes it. `None` for what the stack interpreter refuses (a zero divisor, a result with more
/// digits than the limit), so that it is left to report the error.
#[inline(never)]
fn big_int_arithmetic(
    kind: Kind,
    left: &BigInt,
    right: &BigInt,
    max_integer_digits: usize,
) -> Option<BigInt> {
    let value = match kind {
        Kind::Add | Kind::AddBeforeReturn => left + right,
        Kind::Subtract => left - right,
        Kind::Multiply => left * right,
        Kind::IntegerDivide => left.trunc_div_rem(right)?.0,
        Kind::FloorDivide => left.floor_div_rem(right)?.0,
        Kind::Remainder => left.floor_div_rem(right)?.1,
        _ => return None,
    };
    (!value.exceeds_digits(max_integer_digits)).then_some(value)
}

/// Run from `pc` until an instruction hands back to the stack interpreter.
pub(super) fn run_registers<H: VmHost>(
    program: &RegisterProgram,
    mut pc: usize,
    run: RegisterRun<'_, '_, H>,
) -> Result<RegisterExit, RuntimeError> {
    let RegisterRun {
        host,
        artifact,
        function,
        locals,
        stack,
        fuel,
        budget,
        limits,
        depth,
        shared,
        pool,
        nest,
    } = run;
    // Where the stack of the inlined call being run begins.
    let mut inline_base = 0usize;
    'run: loop {
        let instruction = &program.code[pc];
        // Where the stack interpreter takes over when this instruction leaves, whether it polls
        // cancellation first, and whether the stack must be rebuilt for it.
        let mut leave_ip = instruction.start as usize;
        let mut leave_polling = false;
        'leave: {
            macro_rules! exit {
                () => {{
                    break 'leave;
                }};
            }
            // An error raised here inside an inlined callee gains the call, as a frame's would.
            macro_rules! raise {
                ($error:expr) => {{
                    let mut error: RuntimeError = $error;
                    if instruction.inline != 0 {
                        let call = &program.inlines[instruction.inline as usize - 1];
                        error.trace.push(function.code[call.call_ip as usize].span);
                    }
                    return Err(error);
                }};
            }
            macro_rules! read {
                ($source:expr) => {
                    match $source {
                        Src::Local(slot) => &locals[slot as usize],
                        Src::Const(index) => &program.consts[index as usize],
                        Src::Stack(distance) => {
                            match stack.len().checked_sub(distance as usize + 1) {
                                Some(position) => &stack[position],
                                None => exit!(),
                            }
                        }
                    }
                };
            }
            // Everything that can refuse, checked together: a refusal takes nothing, so the
            // stack interpreter replays the range and reports it at its own instruction.
            macro_rules! commit {
                ($own:expr) => {{
                    let needed = u64::from(instruction.fuel);
                    if fuel.remaining < needed {
                        exit!();
                    }
                    let mut charge: usize = $own;
                    // Most instructions have no pending `Load` to charge.
                    if instruction.charges_start != instruction.charges_end {
                        for source in &program.charges
                            [instruction.charges_start as usize..instruction.charges_end as usize]
                        {
                            let value = match *source {
                                Src::Local(slot) => &locals[slot as usize],
                                Src::Const(index) => &program.consts[index as usize],
                                Src::Stack(_) => {
                                    unreachable!("charges only name locals and constants")
                                }
                            };
                            charge = charge.saturating_add(cloned_value_allocation_fast(value));
                        }
                    }
                    if charge != 0 && !budget.allocate(charge) {
                        exit!();
                    }
                    fuel.remaining -= needed;
                }};
            }
            macro_rules! drop_operands {
                () => {
                    for _ in 0..instruction.pops {
                        if let Some(value) = stack.pop() {
                            drop_value_fast(value);
                        }
                    }
                };
            }
            macro_rules! jump {
                ($target:expr, $backward:expr) => {{
                    let target = $target as usize;
                    if $backward && (budget.is_cancelled() || host.externally_cancelled()) {
                        leave_ip = program.code[target].start as usize;
                        leave_polling = true;
                        break 'leave;
                    }
                    pc = target;
                    continue 'run;
                }};
            }
            macro_rules! finish_value {
                ($value:expr) => {{
                    let value = $value;
                    match instruction.dest {
                        Dest::Push => stack.push(value),
                        Dest::Local(slot) => {
                            drop_value_fast(std::mem::replace(&mut locals[slot as usize], value));
                        }
                        Dest::Branch { .. } => unreachable!("only Bool results branch"),
                    }
                    pc += 1;
                    continue 'run;
                }};
            }
            macro_rules! finish_bool {
                ($value:expr) => {{
                    let value: bool = $value;
                    drop_operands!();
                    if let Dest::Branch {
                        target,
                        jump_when,
                        backward,
                    } = instruction.dest
                    {
                        if value == jump_when {
                            jump!(target, backward);
                        }
                        pc += 1;
                        continue 'run;
                    }
                    finish_value!(Value::Bool(value))
                }};
            }
            macro_rules! compare {
            ($int:expr, $float:expr, $text:expr) => {{
                let result = match (read!(instruction.a), read!(instruction.b)) {
                    (Value::Int(left), Value::Int(right)) => {
                        let compare: fn(&i64, &i64) -> bool = $int;
                        match (left.small(), right.small()) {
                            (Some(left), Some(right)) => compare(&left, &right),
                            // Beyond i64: the order of the two, as the stack interpreter takes it.
                            _ => compare(&(left.cmp(right) as i8 as i64), &0),
                        }
                    }
                    (Value::Float64(left), Value::Float64(right)) => {
                        let compare: fn(&f64, &f64) -> bool = $float;
                        compare(&left.get(), &right.get())
                    }
                    (Value::Text(left), Value::Text(right)) => {
                        let compare: fn(&str, &str) -> bool = $text;
                        compare(left, right)
                    }
                    _ => exit!(),
                };
                commit!(0);
                finish_bool!(result)
            }};
        }
            macro_rules! arithmetic {
                ($int:expr, $float:expr) => {
                    arithmetic!($int, $float, exit!())
                };
                // `$other` handles any other operand types; it must not fall through.
                ($int:expr, $float:expr, $other:expr) => {{
                    let result = match (read!(instruction.a), read!(instruction.b)) {
                        (Value::Int(left), Value::Int(right)) => {
                            let compute: fn(i64, i64) -> Option<i64> = $int;
                            let small = match (left.small(), right.small()) {
                                (Some(left), Some(right)) => compute(left, right),
                                _ => None,
                            };
                            match small {
                                Some(value) => Value::Int(BigInt::from_i64(value)),
                                // Beyond i64 (an operand, or the result): the stack interpreter's
                                // arithmetic, leaving only for what it would refuse.
                                None => match big_int_arithmetic(
                                    instruction.kind,
                                    left,
                                    right,
                                    limits.max_integer_digits,
                                ) {
                                    Some(value) => Value::Int(value),
                                    None => exit!(),
                                },
                            }
                        }
                        (Value::Float64(left), Value::Float64(right)) => {
                            let compute: fn(f64, f64) -> f64 = $float;
                            match Float64::new(compute(left.get(), right.get())) {
                                Some(value) => Value::Float64(value),
                                None => exit!(),
                            }
                        }
                        _ => $other,
                    };
                    commit!(0);
                    drop_operands!();
                    finish_value!(result)
                }};
            }

            match instruction.kind {
                Kind::Exit => exit!(),
                Kind::Materialize => {
                    program.materialize(instruction.recipe, locals, stack);
                    pc += 1;
                }
                Kind::Move => {
                    commit!(0);
                    let value = match instruction.a {
                        Src::Stack(_) => match stack.pop() {
                            Some(value) => value,
                            None => unreachable!("verified bytecode has an operand to store"),
                        },
                        Src::Local(slot) => clone_value_fast(&locals[slot as usize]),
                        Src::Const(index) => clone_value_fast(&program.consts[index as usize]),
                    };
                    finish_value!(value)
                }
                Kind::Pop => {
                    commit!(0);
                    drop_operands!();
                    pc += 1;
                }
                Kind::Jump { target, backward } => {
                    commit!(0);
                    jump!(target, backward);
                }
                Kind::Truth | Kind::Not => {
                    let Value::Bool(value) = read!(instruction.a) else {
                        exit!()
                    };
                    let value = *value != matches!(instruction.kind, Kind::Not);
                    commit!(0);
                    finish_bool!(value)
                }
                Kind::IsOk => {
                    let value = match read!(instruction.a) {
                        Value::ResultOk(_) => true,
                        Value::ResultErr(_) => false,
                        _ => exit!(),
                    };
                    commit!(0);
                    finish_bool!(value)
                }
                Kind::IsSome => {
                    let value = match read!(instruction.a) {
                        Value::OptionSome(_) => true,
                        Value::OptionNone => false,
                        _ => exit!(),
                    };
                    commit!(0);
                    finish_bool!(value)
                }
                // Integers and floats first; text concatenation is the fallback.
                Kind::Add | Kind::AddBeforeReturn => {
                    arithmetic!(i64::checked_add, |left, right| left + right, {
                        if matches!(instruction.kind, Kind::AddBeforeReturn)
                            && matches!(read!(instruction.a), Value::Text(_))
                        {
                            exit!();
                        }
                        if let (Dest::Local(slot), Value::Text(left)) =
                            (instruction.dest, read!(instruction.a))
                        {
                            // `set s = s + piece`: the stack interpreter appends in place.
                            if matches!(&locals[slot as usize], Value::Text(local) if SharedText::ptr_eq(local, left))
                            {
                                exit!();
                            }
                        }
                        let (Value::Text(left), Value::Text(right)) =
                            (read!(instruction.a), read!(instruction.b))
                        else {
                            exit!()
                        };
                        let Some((charge, value)) = concatenate_text(left, right, limits) else {
                            exit!()
                        };
                        commit!(charge);
                        drop_operands!();
                        finish_value!(value)
                    })
                }
                Kind::Subtract => arithmetic!(i64::checked_sub, |left, right| left - right),
                Kind::Multiply => arithmetic!(i64::checked_mul, |left, right| left * right),
                // A float operand gives a non-finite result here, which leaves, and the stack
                // interpreter reports the type error; so does a zero divisor.
                Kind::IntegerDivide => arithmetic!(i64::checked_div, |_, _| f64::NAN),
                Kind::FloorDivide => arithmetic!(
                    |left, right| {
                        let (quotient, remainder) =
                            (left.checked_div(right)?, left.checked_rem(right)?);
                        let adjust = remainder != 0 && (left < 0) != (right < 0);
                        Some(if adjust { quotient - 1 } else { quotient })
                    },
                    |_, _| f64::NAN
                ),
                Kind::Remainder => arithmetic!(
                    |left, right| {
                        let remainder = left.checked_rem(right)?;
                        let adjust = remainder != 0 && (left < 0) != (right < 0);
                        Some(if adjust { remainder + right } else { remainder })
                    },
                    |_, _| f64::NAN
                ),
                Kind::Equal | Kind::NotEqual => {
                    let equal = values_equal(read!(instruction.a), read!(instruction.b));
                    commit!(0);
                    finish_bool!(equal == matches!(instruction.kind, Kind::Equal))
                }
                Kind::AssertValues => {
                    if !matches!(read!(instruction.c), Value::Bool(true)) {
                        exit!();
                    }
                    commit!(0);
                    drop_operands!();
                    pc += 1;
                }
                Kind::Less => compare!(i64::lt, f64::lt, |left, right| left < right),
                Kind::LessEqual => compare!(i64::le, f64::le, |left, right| left <= right),
                Kind::Greater => compare!(i64::gt, f64::gt, |left, right| left > right),
                Kind::GreaterEqual => compare!(i64::ge, f64::ge, |left, right| left >= right),
                Kind::Index => {
                    let item = match (read!(instruction.a), read!(instruction.b)) {
                        (Value::Map(items), Value::Text(key)) => items.get_text(key),
                        (Value::List(items), Value::Int(position)) => position
                            .small()
                            .and_then(|position| usize::try_from(position).ok())
                            .and_then(|position| items.get(position)),
                        // Lists and maps first; a text index is the fallback.
                        (Value::Text(text), Value::Int(position)) => {
                            let Some((charge, value)) = text_scalar_value(text, position) else {
                                exit!()
                            };
                            commit!(charge);
                            drop_operands!();
                            finish_value!(value)
                        }
                        _ => None,
                    };
                    let Some(item) = item else { exit!() };
                    commit!(cloned_value_allocation_fast(item));
                    let value = clone_value_fast(item);
                    drop_operands!();
                    finish_value!(value)
                }
                Kind::MapHas => {
                    let (Value::Map(items), Value::Text(key)) =
                        (read!(instruction.a), read!(instruction.b))
                    else {
                        exit!()
                    };
                    let value = items.get_text(key).is_some();
                    commit!(0);
                    finish_bool!(value)
                }
                Kind::MapSetLocal => {
                    let Src::Local(slot) = instruction.a else {
                        exit!()
                    };
                    if !matches!(locals[slot as usize], Value::Map(_)) {
                        exit!();
                    }
                    // Out of the local so the key and value can still be read from the others.
                    let Value::Map(mut map) =
                        std::mem::replace(&mut locals[slot as usize], Value::Unit)
                    else {
                        unreachable!("the local was checked just above")
                    };
                    macro_rules! leave {
                        () => {{
                            locals[slot as usize] = Value::Map(map);
                            exit!()
                        }};
                    }
                    let existing = {
                        let key = match read_operand(program, locals, stack, instruction.b) {
                            Some(Value::Text(key)) if key.len() <= limits.max_text_bytes => key,
                            _ => leave!(),
                        };
                        Shared::get_mut(&mut map).and_then(|entries| entries.get_text_mut(key))
                    };
                    let Some(existing) = existing else { leave!() };
                    let within_limits = match read_operand(program, locals, stack, instruction.c) {
                        Some(value) => stored_limit_error(value, limits, Span::default()).is_none(),
                        None => false,
                    };
                    if !within_limits {
                        leave!();
                    }
                    if fuel.remaining < u64::from(instruction.fuel) {
                        leave!();
                    }
                    let mut charge = 0usize;
                    for source in &program.charges
                        [instruction.charges_start as usize..instruction.charges_end as usize]
                    {
                        let value = match *source {
                            // The map itself charges nothing, and it is out of its local here.
                            Src::Local(charged) if charged == slot => continue,
                            Src::Local(charged) => &locals[charged as usize],
                            Src::Const(index) => &program.consts[index as usize],
                            Src::Stack(_) => unreachable!("charges only name locals and constants"),
                        };
                        charge = charge.saturating_add(cloned_value_allocation_fast(value));
                    }
                    if charge != 0 && !budget.allocate(charge) {
                        leave!();
                    }
                    fuel.remaining -= u64::from(instruction.fuel);
                    let value = match instruction.c {
                        Src::Stack(_) => match stack.pop() {
                            Some(value) => value,
                            None => unreachable!("the value was read from the stack just above"),
                        },
                        Src::Local(source) => clone_value_fast(&locals[source as usize]),
                        Src::Const(index) => clone_value_fast(&program.consts[index as usize]),
                    };
                    drop_value_fast(std::mem::replace(existing, value));
                    // The value is already off the stack if it was there; the key may be next.
                    let value_popped = u32::from(matches!(instruction.c, Src::Stack(_)));
                    for _ in value_popped..instruction.pops {
                        drop(stack.pop());
                    }
                    locals[slot as usize] = Value::Map(map);
                    pc += 1;
                }
                Kind::MapAddLocal { unwrap } => {
                    let Value::Text(key) = read!(instruction.b) else {
                        exit!()
                    };
                    let hash = key.key_hash();
                    if !add_to_map_entry(
                        program,
                        instruction,
                        unwrap,
                        hash,
                        locals,
                        stack,
                        fuel,
                        budget,
                        limits,
                    ) {
                        exit!();
                    }
                    pc += 1;
                }
                Kind::GetFieldIs {
                    record,
                    field,
                    nested,
                    some,
                } => {
                    let Some(item) =
                        record_field(read!(instruction.a), record, field, nested, artifact)
                    else {
                        exit!()
                    };
                    let value = match (item, some) {
                        (Value::OptionSome(_), true) | (Value::ResultOk(_), false) => true,
                        (Value::OptionNone, true) | (Value::ResultErr(_), false) => false,
                        _ => exit!(),
                    };
                    // The field's copy is charged as `GetField` charges it, and never made.
                    commit!(cloned_value_allocation_fast(item));
                    finish_bool!(value)
                }
                Kind::GetFieldUnwrap {
                    record,
                    field,
                    nested,
                } => {
                    let Some(item) =
                        record_field(read!(instruction.a), record, field, nested, artifact)
                    else {
                        exit!()
                    };
                    let (Value::OptionSome(payload) | Value::ResultOk(payload)) = item else {
                        exit!()
                    };
                    commit!(cloned_value_allocation_fast(item));
                    let value = clone_value_fast(payload);
                    drop_operands!();
                    finish_value!(value)
                }
                Kind::NumberToText => {
                    let Value::Int(number) = read!(instruction.a) else {
                        exit!()
                    };
                    let Some(number) = number.small() else {
                        exit!()
                    };
                    let (charge, value) = new_text(small_int_text(number));
                    commit!(charge);
                    drop_operands!();
                    finish_value!(value)
                }
                Kind::Length => {
                    let length = match read!(instruction.a) {
                        Value::List(items) => items.len(),
                        Value::Float64List(items) => items.len(),
                        Value::Map(items) => items.len(),
                        Value::Bytes(items) => items.len(),
                        Value::Text(text) => text.char_count(),
                        _ => exit!(),
                    };
                    commit!(0);
                    drop_operands!();
                    finish_value!(Value::Int(BigInt::from_i64(length as i64)))
                }
                Kind::TextTrim => {
                    let Value::Text(text) = read!(instruction.a) else {
                        exit!()
                    };
                    let Some((charge, value)) = trim_text(text) else {
                        exit!()
                    };
                    commit!(charge);
                    drop_operands!();
                    finish_value!(value)
                }
                Kind::TextSplit => {
                    let (Value::Text(text), Value::Text(delimiter)) =
                        (read!(instruction.a), read!(instruction.b))
                    else {
                        exit!()
                    };
                    let Some((charge, value)) = split_text(text, delimiter, limits) else {
                        exit!()
                    };
                    commit!(charge);
                    drop_operands!();
                    finish_value!(value)
                }
                Kind::TextSlice => {
                    let (Value::Text(text), Value::Int(start), Value::Int(end)) = (
                        read!(instruction.a),
                        read!(instruction.b),
                        read!(instruction.c),
                    ) else {
                        exit!()
                    };
                    let Some((charge, value)) = slice_text(text, start, end) else {
                        exit!()
                    };
                    commit!(charge);
                    drop_operands!();
                    finish_value!(value)
                }
                Kind::TextFind => {
                    let (Value::Text(text), Value::Text(needle), Value::Int(from)) = (
                        read!(instruction.a),
                        read!(instruction.b),
                        read!(instruction.c),
                    ) else {
                        exit!()
                    };
                    let Some((charge, value)) = find_text(text, needle, from) else {
                        exit!()
                    };
                    commit!(charge);
                    drop_operands!();
                    finish_value!(value)
                }
                Kind::ListPush { slot } => {
                    let value = read!(instruction.a);
                    if stored_limit_error(value, limits, Span::default()).is_some() {
                        exit!();
                    }
                    let Value::List(items) = &locals[slot as usize] else {
                        exit!()
                    };
                    let len = items.len();
                    if len >= limits.max_collection_items {
                        exit!();
                    }
                    // Pushing the list's own local clones it first, which makes the list shared.
                    let shared =
                        Shared::strong_count(items) > 1 || instruction.a == Src::Local(slot);
                    let capacity = items.capacity();
                    // A large list that must grow is left to the stack interpreter, which
                    // grows it by less than doubling where the memory held is near the limit.
                    if capacity == len
                        && capacity.saturating_mul(size_of::<Value>())
                            >= crate::LIST_GROWTH_CHECK_BYTES
                    {
                        exit!();
                    }
                    commit!(if shared || capacity == len {
                        let grown = capacity.saturating_mul(2).max(len.saturating_add(1)).max(4);
                        size_of::<Vec<Value>>()
                            .saturating_add(grown.saturating_mul(size_of::<Value>()))
                    } else {
                        0
                    });
                    let value = match instruction.a {
                        Src::Stack(_) => match stack.pop() {
                            Some(value) => value,
                            None => unreachable!("the value was read from the stack just above"),
                        },
                        Src::Local(source) => clone_value_fast(&locals[source as usize]),
                        Src::Const(index) => clone_value_fast(&program.consts[index as usize]),
                    };
                    let Value::List(items) = &mut locals[slot as usize] else {
                        unreachable!("the local was checked just above")
                    };
                    Shared::make_mut(items).push(value);
                    pc += 1;
                }
                // As the stack interpreter's `ListSetLocal` does for a list held only in its local,
                // which is updated in place and charged nothing; anything else is left to it.
                Kind::ListSet { slot } => {
                    if instruction.a == Src::Local(slot) || instruction.b == Src::Local(slot) {
                        exit!();
                    }
                    let Value::Int(index) = read!(instruction.a) else {
                        exit!()
                    };
                    let Some(index) = index.small().and_then(|index| usize::try_from(index).ok())
                    else {
                        exit!()
                    };
                    if stored_limit_error(read!(instruction.b), limits, Span::default()).is_some() {
                        exit!();
                    }
                    let Value::List(items) = &locals[slot as usize] else {
                        exit!()
                    };
                    if index >= items.len() || Shared::strong_count(items) != 1 {
                        exit!();
                    }
                    commit!(0);
                    let value = match instruction.b {
                        Src::Stack(_) => match stack.pop() {
                            Some(value) => value,
                            None => unreachable!("the value was read from the stack just above"),
                        },
                        Src::Local(source) => clone_value_fast(&locals[source as usize]),
                        Src::Const(index) => clone_value_fast(&program.consts[index as usize]),
                    };
                    // The index, if it was on the stack, is below the value.
                    if matches!(instruction.a, Src::Stack(_)) {
                        drop(stack.pop());
                    }
                    let Value::List(items) = &mut locals[slot as usize] else {
                        unreachable!("the local was checked just above")
                    };
                    budget.record_list_set_operation();
                    drop_value_fast(std::mem::replace(
                        &mut Shared::make_mut(items)[index],
                        value,
                    ));
                    budget.record_list_set_in_place_update();
                    pc += 1;
                }
                Kind::Negate => {
                    let value = match read!(instruction.a) {
                        Value::Int(value) => match value.small().and_then(i64::checked_neg) {
                            Some(value) => Value::Int(BigInt::from_i64(value)),
                            None => exit!(),
                        },
                        Value::Float64(value) => match Float64::new(-value.get()) {
                            Some(value) => Value::Float64(value),
                            None => exit!(),
                        },
                        _ => exit!(),
                    };
                    commit!(0);
                    drop_operands!();
                    finish_value!(value)
                }
                Kind::Unwrap | Kind::TryOk => {
                    let wrapped = match read!(instruction.a) {
                        Value::ResultOk(_) => true,
                        Value::OptionSome(_) => instruction.kind == Kind::Unwrap,
                        _ => false,
                    };
                    if !wrapped {
                        exit!();
                    }
                    commit!(0);
                    let value = match instruction.a {
                        Src::Stack(_) => match stack.pop() {
                            Some(Value::ResultOk(payload) | Value::OptionSome(payload)) => *payload,
                            _ => unreachable!("the operand was checked just above"),
                        },
                        source => match read!(source) {
                            Value::ResultOk(payload) | Value::OptionSome(payload) => {
                                clone_value_fast(payload)
                            }
                            _ => unreachable!("the operand was checked just above"),
                        },
                    };
                    finish_value!(value)
                }
                Kind::GetField {
                    record,
                    field,
                    nested,
                } => {
                    let Value::Record(name, fields) = read!(instruction.a) else {
                        exit!()
                    };
                    let Some(definition) = artifact.records.get(record as usize) else {
                        exit!()
                    };
                    let (Some(expected), Some(item)) = (
                        definition.fields.get(field as usize),
                        fields.get(field as usize),
                    ) else {
                        exit!()
                    };
                    if *name != definition.name
                        || !field_matches(item, &expected.ty, nested, &artifact.records)
                    {
                        exit!();
                    }
                    commit!(cloned_value_allocation_fast(item));
                    let value = clone_value_fast(item);
                    drop_operands!();
                    finish_value!(value)
                }
                Kind::MakeOk | Kind::MakeErr | Kind::MakeSome => {
                    commit!(size_of::<Value>());
                    let value = match instruction.a {
                        Src::Stack(_) => match stack.pop() {
                            Some(value) => value,
                            None => unreachable!("verified bytecode has an operand to wrap"),
                        },
                        Src::Local(slot) => clone_value_fast(&locals[slot as usize]),
                        Src::Const(index) => clone_value_fast(&program.consts[index as usize]),
                    };
                    let payload = Box::new(value);
                    finish_value!(match instruction.kind {
                        Kind::MakeOk => Value::ResultOk(payload),
                        Kind::MakeErr => Value::ResultErr(payload),
                        _ => Value::OptionSome(payload),
                    })
                }
                Kind::MakeRecord { record, count } => {
                    let count = count as usize;
                    let Some(definition) = artifact.records.get(record as usize) else {
                        exit!()
                    };
                    if count != definition.fields.len() || stack.len() < count {
                        exit!();
                    }
                    let record_bytes = size_of::<Vec<Value>>()
                        .saturating_add(count.saturating_mul(size_of::<Value>()))
                        .saturating_add(definition.name.len());
                    commit!(record_bytes);
                    let fields = stack.split_off(stack.len() - count);
                    finish_value!(Value::Record(definition.name.clone(), Shared::new(fields)))
                }
                Kind::JsonGet => {
                    let Some(child) =
                        json_field(read!(instruction.a), read!(instruction.b), limits)
                    else {
                        exit!()
                    };
                    let result = Value::ResultOk(Box::new(Value::Json(Shared::clone(child))));
                    commit!(0);
                    drop_operands!();
                    finish_value!(result)
                }
                Kind::JsonGetInt => {
                    let Some(field) =
                        json_field(read!(instruction.a), read!(instruction.b), limits)
                            .and_then(|child| json_small_int(child))
                    else {
                        exit!()
                    };
                    commit!(0);
                    drop_operands!();
                    finish_value!(Value::ResultOk(Box::new(field)))
                }
                Kind::JsonGetText => {
                    let Some(text) = json_field(read!(instruction.a), read!(instruction.b), limits)
                        .and_then(|child| json_text(child, limits))
                    else {
                        exit!()
                    };
                    commit!(size_of::<String>().saturating_add(text.len()));
                    let text = SharedText::clone(text);
                    drop_operands!();
                    finish_value!(Value::ResultOk(Box::new(Value::Text(text))))
                }
                Kind::UnwrapJsonInt => {
                    let Value::ResultOk(payload) = read!(instruction.a) else {
                        exit!()
                    };
                    let Value::Json(child) = payload.as_ref() else {
                        exit!()
                    };
                    let Some(field) = json_small_int(child) else {
                        exit!()
                    };
                    commit!(0);
                    drop_operands!();
                    finish_value!(Value::ResultOk(Box::new(field)))
                }
                Kind::UnwrapJsonText => {
                    let Value::ResultOk(payload) = read!(instruction.a) else {
                        exit!()
                    };
                    let Value::Json(child) = payload.as_ref() else {
                        exit!()
                    };
                    let Some(text) = json_text(child, limits) else {
                        exit!()
                    };
                    commit!(size_of::<String>().saturating_add(text.len()));
                    let text = SharedText::clone(text);
                    drop_operands!();
                    finish_value!(Value::ResultOk(Box::new(Value::Text(text))))
                }
                Kind::ParseInt => {
                    let Some(parsed) = parse_short_digits(read!(instruction.a)) else {
                        exit!()
                    };
                    commit!(0);
                    drop_operands!();
                    finish_value!(Value::ResultOk(Box::new(parsed)))
                }
                Kind::IndexParseInt => {
                    let (Value::List(items), Value::Int(position)) =
                        (read!(instruction.a), read!(instruction.b))
                    else {
                        exit!()
                    };
                    let Some(item) = position
                        .small()
                        .and_then(|position| usize::try_from(position).ok())
                        .and_then(|position| items.get(position))
                    else {
                        exit!()
                    };
                    let Some(parsed) = parse_short_digits(item) else {
                        exit!()
                    };
                    commit!(cloned_value_allocation_fast(item));
                    drop_operands!();
                    finish_value!(Value::ResultOk(Box::new(parsed)))
                }
                Kind::UnwrapGetField {
                    record,
                    field,
                    nested,
                } => {
                    let (Value::ResultOk(payload) | Value::OptionSome(payload)) =
                        read!(instruction.a)
                    else {
                        exit!()
                    };
                    let Value::Record(name, fields) = payload.as_ref() else {
                        exit!()
                    };
                    let Some(definition) = artifact.records.get(record as usize) else {
                        exit!()
                    };
                    let (Some(expected), Some(item)) = (
                        definition.fields.get(field as usize),
                        fields.get(field as usize),
                    ) else {
                        exit!()
                    };
                    if *name != definition.name
                        || !field_matches(item, &expected.ty, nested, &artifact.records)
                    {
                        exit!();
                    }
                    commit!(cloned_value_allocation_fast(item));
                    let value = clone_value_fast(item);
                    drop_operands!();
                    finish_value!(value)
                }
                Kind::Host {
                    op_ip,
                    check_result,
                } => {
                    commit!(0);
                    for source in &program.charges
                        [instruction.charges_start as usize..instruction.charges_end as usize]
                    {
                        stack.push(match *source {
                            Src::Local(slot) => clone_value_fast(&locals[slot as usize]),
                            Src::Const(index) => clone_value_fast(&program.consts[index as usize]),
                            Src::Stack(_) => unreachable!("charges only name locals and constants"),
                        });
                    }
                    let (function, depth) = match instruction.inline {
                        0 => (function, depth),
                        inline => (
                            &artifact.functions
                                [program.inlines[inline as usize - 1].function as usize],
                            depth.saturating_add(1),
                        ),
                    };
                    let operation = &function.code[op_ip as usize];
                    if let Err(error) = host.host_op(HostOpContext {
                        instruction: operation,
                        function,
                        stack: &mut *stack,
                        locals: &mut *locals,
                        budget,
                        depth,
                    }) {
                        raise!(error);
                    }
                    // A host operation can stop early on cancellation, leaving no result behind.
                    if budget.is_cancelled() || host.externally_cancelled() {
                        leave_ip = op_ip as usize + 1;
                        leave_polling = true;
                        break 'leave;
                    }
                    if check_result {
                        if let Some(result) = stack.last() {
                            if let Some(error) = value_limit_error(result, limits, operation.span) {
                                raise!(error);
                            }
                        }
                    }
                    pc += 1;
                }
                Kind::CallNone => {
                    let depth = depth + usize::from(instruction.inline != 0);
                    if depth.saturating_add(1) >= limits.call_depth_limit {
                        exit!();
                    }
                    commit!(0);
                    finish_value!(Value::OptionNone)
                }
                Kind::CallSome => {
                    let depth = depth + usize::from(instruction.inline != 0);
                    if depth.saturating_add(1) >= limits.call_depth_limit
                        || fuel.remaining < u64::from(instruction.fuel)
                    {
                        exit!();
                    }
                    let Some(value) = stack.pop() else { exit!() };
                    let charged = budget.allocate(size_of::<Value>());
                    // What the callee's `Return` checks: a value that holds a record by
                    // `stored_limit_error`, any other by `value_limit_error`.
                    let stored = crate::holds_record(&value)
                        && stored_limit_error(&value, limits, Span::default()).is_none();
                    let wrapped = Value::OptionSome(Box::new(value));
                    let within_limits = charged
                        && (stored
                            || value_limit_error(&wrapped, limits, Span::default()).is_none());
                    if !within_limits {
                        if charged {
                            budget.refund_allocation(size_of::<Value>());
                        }
                        let Value::OptionSome(value) = wrapped else {
                            unreachable!("the wrapper was built just above")
                        };
                        stack.push(*value);
                        exit!();
                    }
                    fuel.remaining -= u64::from(instruction.fuel);
                    finish_value!(wrapped)
                }
                Kind::InlineEnter { inline } => {
                    let call = &program.inlines[inline as usize - 1];
                    let arguments = call.arguments as usize;
                    // What the stack interpreter checks before it runs a callee in place, and what
                    // the callee's frame checks as it starts. Anything else is left to them.
                    if program.left.too_often(inline)
                        || !shared.nest_calls
                        || nest >= NESTED_CALL_LIMIT
                        || depth.saturating_add(1) >= limits.call_depth_limit
                        || stack.len() < arguments
                        || budget.is_cancelled()
                        || host.externally_cancelled()
                        || !host.starts_vm_frame_directly(call.function as usize)
                    {
                        exit!();
                    }
                    commit!(0);
                    #[cfg(debug_assertions)]
                    INLINE_COUNTS[0].fetch_add(1, Ordering::Relaxed);
                    match call.after {
                        AfterCall::Nothing => {}
                        AfterCall::Store(slot) => release_dead_local(&mut locals[slot as usize]),
                        AfterCall::Return => {
                            locals[..function.local_count]
                                .iter_mut()
                                .for_each(release_dead_local);
                        }
                    }
                    if locals.len() < program.locals as usize {
                        locals.resize_with(program.locals as usize, || Value::Unit);
                    }
                    inline_base = stack.len() - arguments;
                    let first = call.base as usize;
                    for (local, argument) in
                        locals[first..].iter_mut().zip(stack.drain(inline_base..))
                    {
                        *local = argument;
                    }
                    pc += 1;
                }
                Kind::InlineReturn => {
                    let call = &program.inlines[instruction.inline as usize - 1];
                    let callee = &artifact.functions[call.function as usize];
                    program.left.stayed(instruction.inline);
                    if returned_value_error(
                        read!(instruction.a),
                        callee,
                        &artifact.records,
                        limits,
                        Span::default(),
                    )
                    .is_some()
                    {
                        exit!();
                    }
                    commit!(0);
                    let value = match instruction.a {
                        Src::Stack(_) => match stack.pop() {
                            Some(value) => value,
                            None => unreachable!("the value was read from the stack just above"),
                        },
                        // The local ends with the frame, so its value moves out.
                        Src::Local(slot) => {
                            std::mem::replace(&mut locals[slot as usize], Value::Unit)
                        }
                        Src::Const(index) => clone_value_fast(&program.consts[index as usize]),
                    };
                    let first = call.base as usize;
                    for local in &mut locals[first..first + call.locals as usize] {
                        drop_value_fast(std::mem::replace(local, Value::Unit));
                    }
                    stack.truncate(inline_base);
                    stack.push(value);
                    // The caller polls cancellation when a call returns.
                    if budget.is_cancelled() || host.externally_cancelled() {
                        return Ok(RegisterExit {
                            ip: call.call_ip as usize + 1,
                            poll_cancellation: true,
                            step: None,
                        });
                    }
                    pc = call.join as usize;
                }
                Kind::MapSetBeforeReturn => {
                    let Src::Local(slot) = instruction.a else {
                        exit!()
                    };
                    let Value::Map(map) = &locals[slot as usize] else {
                        exit!()
                    };
                    let Value::Text(key) = read!(instruction.b) else {
                        exit!()
                    };
                    if key.len() > limits.max_text_bytes
                        || stored_limit_error(read!(instruction.c), limits, Span::default())
                            .is_some()
                    {
                        exit!();
                    }
                    // The stack interpreter releases the frame's locals that hold the map, since the
                    // return ends them, and updates the map in place when nothing else holds it.
                    let frame = match instruction.inline {
                        0 => 0..locals.len(),
                        inline => {
                            let call = &program.inlines[inline as usize - 1];
                            call.base as usize..(call.base + call.locals) as usize
                        }
                    };
                    let holders = locals[frame.clone()]
                        .iter()
                        .filter(
                            |local| matches!(local, Value::Map(held) if Shared::ptr_eq(held, map)),
                        )
                        .count();
                    if Shared::strong_count(map) != holders {
                        exit!();
                    }
                    let position = map.position_of_text(key);
                    if position.is_none() && map.len() >= limits.max_collection_items {
                        exit!();
                    }
                    let new_key = match position {
                        Some(_) => None,
                        None => Some(SharedText::clone(key)),
                    };
                    commit!(match &new_key {
                        Some(key) => size_of::<(String, Value)>().saturating_add(key.len()),
                        None => 0,
                    });
                    let value = match instruction.c {
                        Src::Stack(_) => match stack.pop() {
                            Some(value) => value,
                            None => unreachable!("the value was read from the stack just above"),
                        },
                        Src::Local(source) => clone_value_fast(&locals[source as usize]),
                        Src::Const(index) => clone_value_fast(&program.consts[index as usize]),
                    };
                    // The value is already off the stack if it was there; the key may be next.
                    let value_popped = u32::from(matches!(instruction.c, Src::Stack(_)));
                    for _ in value_popped..instruction.pops {
                        drop(stack.pop());
                    }
                    let Value::Map(mut map) =
                        std::mem::replace(&mut locals[slot as usize], Value::Unit)
                    else {
                        unreachable!("the local was checked just above")
                    };
                    for local in &mut locals[frame] {
                        if matches!(local, Value::Map(held) if Shared::ptr_eq(held, &map)) {
                            *local = Value::Unit;
                        }
                    }
                    let entries = Shared::make_mut(&mut map);
                    match (position, new_key) {
                        (Some(position), _) => {
                            drop_value_fast(std::mem::replace(
                                entries.value_at_mut(position),
                                value,
                            ));
                        }
                        (None, Some(key)) => {
                            entries.insert(key, value);
                        }
                        (None, None) => unreachable!("a key that is not held is inserted"),
                    }
                    finish_value!(Value::Map(map))
                }
            }
            continue 'run;
        }
        if !leave_polling && instruction.recipe != NO_RECIPE {
            program.materialize(instruction.recipe, locals, stack);
        }
        if instruction.inline == 0 {
            return Ok(RegisterExit {
                ip: leave_ip,
                poll_cancellation: leave_polling,
                step: None,
            });
        }
        // Inside an inlined callee: its own frame takes over from here to its return.
        let call = &program.inlines[instruction.inline as usize - 1];
        program.left.left(instruction.inline);
        let step = leave_inlined(
            host,
            call,
            leave_ip,
            function.code[call.call_ip as usize].span,
            inline_base,
            locals,
            stack,
            fuel,
            budget,
            shared,
            pool,
            depth,
            nest,
        )?;
        if step.is_some() || budget.is_cancelled() || host.externally_cancelled() {
            return Ok(RegisterExit {
                ip: call.call_ip as usize + 1,
                poll_cancellation: true,
                step,
            });
        }
        pc = call.join as usize;
    }
}

/// As the stack interpreter's `Call` releases a local whose value is dead once the call starts.
#[inline]
fn release_dead_local(local: &mut Value) {
    if matches!(
        local,
        Value::Map(_) | Value::List(_) | Value::Float64List(_) | Value::Text(_)
    ) {
        drop_value_fast(std::mem::replace(local, Value::Unit));
    }
}

// The text operations of this form are kept out of the dispatch loop so the arithmetic and
// collection paths stay compact. Each returns the allocation the plain instruction charges
// and the result, or `None` for anything the stack interpreter must handle.

fn new_text(text: SharedText) -> (usize, Value) {
    (
        size_of::<String>().saturating_add(text.len()),
        Value::Text(text),
    )
}

/// `Kind::MapAddLocal`, out of the dispatch loop: true when the entry was updated and the
/// range charged; false, with nothing changed, when the stack interpreter must run it.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn add_to_map_entry(
    program: &RegisterProgram,
    instruction: &Instr,
    unwrap: bool,
    hash: u64,
    locals: &mut [Value],
    stack: &[Value],
    fuel: &mut InstructionFuel<'_>,
    budget: &Budget,
    limits: &VmLimits,
) -> bool {
    let Src::Local(slot) = instruction.a else {
        return false;
    };
    if !matches!(locals[slot as usize], Value::Map(_)) {
        return false;
    }
    // Out of the local so the key and addend can still be read from the others.
    let Value::Map(mut map) = std::mem::replace(&mut locals[slot as usize], Value::Unit) else {
        unreachable!("the local was checked just above")
    };
    let mut update = || -> Option<()> {
        let addend = match (read_operand(program, locals, stack, instruction.c)?, unwrap) {
            (Value::ResultOk(payload) | Value::OptionSome(payload), true) => payload.as_ref(),
            (value, false) => value,
            _ => return None,
        };
        let Value::Int(addend) = addend else {
            return None;
        };
        let addend = addend.small()?;
        let Value::Text(key) = read_operand(program, locals, stack, instruction.b)? else {
            return None;
        };
        if key.len() > limits.max_text_bytes {
            return None;
        }
        let existing = Shared::get_mut(&mut map)?.get_mut_hashed(hash, key.as_ref())?;
        let Value::Int(current) = existing else {
            return None;
        };
        let sum = current.small()?.checked_add(addend)?;
        if fuel.remaining < u64::from(instruction.fuel) {
            return None;
        }
        let mut charge = 0usize;
        for source in
            &program.charges[instruction.charges_start as usize..instruction.charges_end as usize]
        {
            let value = match *source {
                // The map itself charges nothing, and it is out of its local here.
                Src::Local(charged) if charged == slot => continue,
                Src::Local(charged) => &locals[charged as usize],
                Src::Const(index) => &program.consts[index as usize],
                Src::Stack(_) => unreachable!("charges only name locals and constants"),
            };
            charge = charge.saturating_add(cloned_value_allocation_fast(value));
        }
        if charge != 0 && !budget.allocate(charge) {
            return None;
        }
        fuel.remaining -= u64::from(instruction.fuel);
        drop_value_fast(std::mem::replace(
            existing,
            Value::Int(BigInt::from_i64(sum)),
        ));
        Some(())
    };
    let updated = update().is_some();
    locals[slot as usize] = Value::Map(map);
    updated
}

/// The field `GetField` would read, when the value is that record and the field has its type.
#[inline(always)]
fn record_field<'v>(
    value: &'v Value,
    record: u32,
    field: u32,
    nested: u32,
    artifact: &Artifact,
) -> Option<&'v Value> {
    let Value::Record(name, fields) = value else {
        return None;
    };
    let definition = artifact.records.get(record as usize)?;
    let expected = definition.fields.get(field as usize)?;
    let item = fields.get(field as usize)?;
    (*name == definition.name && field_matches(item, &expected.ty, nested, &artifact.records))
        .then_some(item)
}

/// An `i64` in decimal, as `int_to_text` gives it.
#[inline(never)]
fn small_int_text(number: i64) -> SharedText {
    let mut digits = [0u8; 20];
    let mut at = digits.len();
    let mut rest = number.unsigned_abs();
    loop {
        at -= 1;
        digits[at] = b'0' + (rest % 10) as u8;
        rest /= 10;
        if rest == 0 {
            break;
        }
    }
    if number < 0 {
        at -= 1;
        digits[at] = b'-';
    }
    match std::str::from_utf8(&digits[at..]) {
        Ok(text) => SharedText::from(text),
        Err(_) => unreachable!("decimal digits and a sign are ASCII"),
    }
}

#[inline(never)]
fn concatenate_text(
    left: &SharedText,
    right: &SharedText,
    limits: &VmLimits,
) -> Option<(usize, Value)> {
    let bytes = left.len().saturating_add(right.len());
    // A large text is left to the stack interpreter, which charges it before it makes it.
    if bytes > limits.max_text_bytes || bytes >= SharedText::SPARING_GROWTH_BYTES {
        return None;
    }
    Some(new_text(SharedText::concat(left, right, 0, false)))
}

#[inline(never)]
fn text_scalar_value(text: &SharedText, position: &BigInt) -> Option<(usize, Value)> {
    text_scalar_at(text, position.to_usize()?).map(new_text)
}

#[inline(never)]
fn trim_text(text: &SharedText) -> Option<(usize, Value)> {
    let trimmed = text.trim();
    Some(if trimmed.len() == text.len() {
        (0, Value::Text(SharedText::clone(text)))
    } else {
        new_text(SharedText::from(trimmed))
    })
}

#[inline(never)]
fn split_text(
    text: &SharedText,
    delimiter: &SharedText,
    limits: &VmLimits,
) -> Option<(usize, Value)> {
    if delimiter.is_empty() {
        return None;
    }
    let offsets = text_match_offsets(
        text,
        delimiter,
        limits.max_collection_items.saturating_sub(1),
    )?;
    let count = offsets.len() + 1;
    let field_bytes = text.len() - (count - 1) * delimiter.len();
    Some((
        text_list_allocation(count, field_bytes),
        Value::from_list_items(text_split_at(text, &offsets, delimiter.len())),
    ))
}

#[inline(never)]
fn slice_text(text: &SharedText, start: &BigInt, end: &BigInt) -> Option<(usize, Value)> {
    let (start, end) = (start.to_usize()?, end.to_usize()?);
    if start > end {
        return None;
    }
    let (byte_start, byte_end) = text_scalar_range(text, start, end)?;
    Some(if byte_start == 0 && byte_end == text.len() {
        (0, Value::Text(SharedText::clone(text)))
    } else {
        new_text(SharedText::from(&text[byte_start..byte_end]))
    })
}

#[inline(never)]
fn find_text(text: &SharedText, needle: &SharedText, from: &BigInt) -> Option<(usize, Value)> {
    let found = text_find_scalar(text, needle, from.to_usize()?)?;
    let found = match found {
        Some(index) => BigInt::from_usize(index),
        None => BigInt::from_i64(-1),
    };
    Some((0, Value::Int(found)))
}

#[inline]
fn read_operand<'v>(
    program: &'v RegisterProgram,
    locals: &'v [Value],
    stack: &'v [Value],
    source: Src,
) -> Option<&'v Value> {
    match source {
        Src::Local(slot) => locals.get(slot as usize),
        Src::Const(index) => program.consts.get(index as usize),
        Src::Stack(distance) => stack
            .len()
            .checked_sub(distance as usize + 1)
            .and_then(|position| stack.get(position)),
    }
}

#[inline]
fn json_field<'v>(
    json: &'v Value,
    key: &Value,
    limits: &VmLimits,
) -> Option<&'v Shared<SharedJson>> {
    let (Value::Json(json), Value::Text(key)) = (json, key) else {
        return None;
    };
    if key.len() > limits.max_text_bytes {
        return None;
    }
    json.as_object()?.get(key.as_ref())
}

#[inline]
fn json_small_int(json: &SharedJson) -> Option<Value> {
    let number = json.as_number()?.as_i64()?;
    Some(Value::Int(BigInt::from_i64(number)))
}

#[inline]
fn json_text<'v>(json: &'v SharedJson, limits: &VmLimits) -> Option<&'v SharedText> {
    match json {
        SharedJson::String(text) if text.len() <= limits.max_text_bytes => Some(text),
        _ => None,
    }
}

/// Up to 18 unsigned digits always fit an `i64`. Everything else takes the host's parser.
#[inline]
fn parse_short_digits(value: &Value) -> Option<Value> {
    let Value::Text(text) = value else {
        return None;
    };
    if text.is_empty() || text.len() > 18 || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let parsed = text
        .bytes()
        .fold(0i64, |total, byte| total * 10 + i64::from(byte - b'0'));
    Some(Value::Int(BigInt::from_i64(parsed)))
}
