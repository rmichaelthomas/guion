//! Flow analysis for data terms: where labelled record fields can go. See
//! `docs/design-data-terms.md` and `docs/terms.md`.
//!
//! The analysis runs over artifact bytecode. Each function is interpreted abstractly: every
//! stack slot and local holds a set of *taints* (a label read from a record field, or one of the
//! function's parameters) and, where it is one known constant, that constant. Reading a
//! labelled field (`GetField`, `MapRecordGet`) adds the field's labels; every other instruction
//! pushes the join of everything it popped, which is the sound default for an instruction the
//! analysis has no rule for. Branches join, and each function is iterated to a fixed point.
//!
//! A record *held whole* carries the labels of its fields, at any depth, without any field being
//! read. Its type says which, so they are not kept on the value: they are added where a value
//! is used up, by an effect, by the message of an error, or by an instruction whose result no
//! longer has that type (`to_text`, an f-text hole, a comparison). The types of the operands and
//! results of every instruction come from the verifier.
//!
//! Calls use summaries: which taints reach a function's return value, and which reach each
//! effect (a *sink*) inside it or below it, with parameters left symbolic and substituted at
//! each call. Summaries are recomputed until none changes, so recursion terminates. A call
//! through a function value (`CallFn`, `map_list` and every instruction that pops a function)
//! joins all its operands into its result and reaches every sink of every function the program
//! forms as a value, as `possible` rather than `proven`.
//!
//! Every popped operand of an effect counts as data reaching it, including the target: a
//! labelled value used as a host is reported. The stack effect of each instruction comes from
//! the verifier, which simulates every instruction's types; only the targets need a table here.

use crate::{effects, terms};
use guion_model::{
    Artifact, CollectionFunction, FramesFunction, HigherOrderKind, Op, ParquetFunction,
    ProcessFunction, Type,
};
use guion_vm_core::{SharedSlots, SharedStack};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Taint {
    /// A label, with where it was read (`Record.field` and the source position).
    Label { label: Arc<str>, origin: Arc<str> },
    /// The function's parameter of this index, resolved where the function is called.
    Param(usize),
}

/// The locals known to hold an `Ok` when a `Bool` has one of its two values.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Facts {
    /// The `Bool` never has this value.
    Never,
    Known(BTreeSet<usize>),
}

impl Default for Facts {
    fn default() -> Self {
        Facts::Known(BTreeSet::new())
    }
}

impl Facts {
    /// What is known on either of two ways here: what both say.
    fn join(&mut self, other: &Facts) {
        match (&mut *self, other) {
            (_, Facts::Never) => {}
            (Facts::Never, known) => *self = known.clone(),
            (Facts::Known(mine), Facts::Known(theirs)) => {
                mine.retain(|slot| theirs.contains(slot));
            }
        }
    }

    fn insert(&mut self, slot: usize) {
        if let Facts::Known(slots) = self {
            slots.insert(slot);
        }
    }

    fn forget(&mut self, slot: usize) {
        if let Facts::Known(slots) = self {
            slots.remove(&slot);
        }
    }

    fn mentions(&self, slot: usize) -> bool {
        matches!(self, Facts::Known(slots) if slots.contains(&slot))
    }
}

/// Labels a type holds, each with the `Record.field` that carries it.
type Held = BTreeSet<(Arc<str>, Arc<str>)>;

/// Add the labels of every record a value of this type can hold.
fn held_by(ty: &Type, records: &HashMap<&str, Held>, held: &mut Held) {
    match ty {
        Type::Record(name) => {
            held.extend(records.get(name.as_str()).into_iter().flatten().cloned())
        }
        Type::RecordApp(_, arguments) => {
            for argument in arguments {
                held_by(argument, records, held);
            }
        }
        Type::List(item)
        | Type::Map(item)
        | Type::IntMap(item)
        | Type::Option(item)
        | Type::Task(item)
        | Type::Channel(item) => held_by(item, records, held),
        Type::Result(ok, err) => {
            held_by(ok, records, held);
            held_by(err, records, held);
        }
        // A function value shows only its name, and what it captured is read where it is used.
        Type::Fn(_, _) => {}
        Type::Int
        | Type::Float64
        | Type::Bool
        | Type::Text
        | Type::Bytes
        | Type::TaskError
        | Type::Json
        | Type::JsonError
        | Type::FileError
        | Type::HttpError
        | Type::NativeResource(_)
        | Type::Array(_)
        | Type::Unit => {}
    }
}

/// The labels each record holds: its own fields' and, through any number of records and
/// containers, their fields'. Records may refer to each other, so this goes round until
/// nothing is added.
fn record_labels(artifact: &Artifact) -> HashMap<&str, Held> {
    let mut records: HashMap<&str, Held> = HashMap::new();
    loop {
        let mut changed = false;
        for record in &artifact.records {
            let mut held = Held::new();
            for field in &record.fields {
                let origin: Arc<str> = format!("{}.{}", record.name, field.name).into();
                for label in &field.labels {
                    held.insert((label.as_str().into(), Arc::clone(&origin)));
                }
                held_by(&field.ty, &records, &mut held);
            }
            let known = records.entry(&record.name).or_default();
            if *known != held {
                *known = held;
                changed = true;
            }
        }
        if !changed {
            return records;
        }
    }
}

/// Whether an instruction's result says nothing about what its operands hold: a length, a test
/// of presence, a map's keys. Also the calls, whose callees are looked at with their own
/// parameters' types, and the instructions that only make a function value.
fn leaves_contents(op: &Op) -> bool {
    matches!(
        op,
        Op::Length
            | Op::IsOk
            | Op::IsSome
            | Op::GetError
            | Op::Unwrap
            | Op::MapHas
            | Op::MapKeys
            | Op::Collection(CollectionFunction::IntMapKeys)
            | Op::CollectionLocal(CollectionFunction::IntMapKeys, _)
            | Op::MakeFn(_)
            | Op::MakeClosure(_, _)
            | Op::CallFn(_)
            | Op::HigherOrder(
                HigherOrderKind::SortBy
                    | HigherOrderKind::SortByKey
                    | HigherOrderKind::SortByIntKey
                    | HigherOrderKind::MergeSortedByIntKey
                    | HigherOrderKind::ParallelMap
                    | HigherOrderKind::MapList
                    | HigherOrderKind::FilterList
                    | HigherOrderKind::FoldList
                    | HigherOrderKind::AnyList
                    | HigherOrderKind::AllList
                    | HigherOrderKind::TryMapList
                    | HigherOrderKind::TryParallelMap
                    | HigherOrderKind::StartTask
            )
    )
}

/// What the analysis knows about one value.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Abs {
    taints: BTreeSet<Taint>,
    /// The value is exactly this constant (text, or an integer's digits).
    literal: Option<Arc<str>>,
    /// The value is exactly this parameter, unchanged.
    param: Option<usize>,
    /// On the stack: the value is what this local holds.
    local: Option<usize>,
    /// On the stack: what a `Bool` says about which locals hold an `Ok`, when it is false and
    /// when it is true.
    tests: [Facts; 2],
    /// A `Result` the program has found to be `Ok` on every way here.
    ok: bool,
}

impl Abs {
    fn join(&mut self, other: &Abs) {
        self.taints.extend(other.taints.iter().cloned());
        if self.literal != other.literal {
            self.literal = None;
        }
        if self.param != other.param {
            self.param = None;
        }
        if self.local != other.local {
            self.local = None;
        }
        for (facts, others) in self.tests.iter_mut().zip(&other.tests) {
            facts.join(others);
        }
        self.ok &= other.ok;
    }

    fn joined(values: &[Abs]) -> Abs {
        let mut taints = BTreeSet::new();
        for value in values {
            taints.extend(value.taints.iter().cloned());
        }
        Abs {
            taints,
            ..Abs::default()
        }
    }
}

/// Where a sink sends data.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Target {
    /// The effect has no target (printing, the clock).
    Nothing,
    Literal(Arc<str>),
    /// Whatever the function's parameter of this index is at the call.
    Param(usize),
    /// Only known while running.
    Computed,
}

impl Target {
    fn join(&self, other: &Target) -> Target {
        if self == other {
            self.clone()
        } else {
            Target::Computed
        }
    }
}

/// One effect reached along one call path.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct SinkKey {
    kind: &'static str,
    /// The function and instruction where the effect happens.
    function: usize,
    pc: usize,
    /// The call chain from the summarised function down to `function`.
    path: Vec<usize>,
    /// Reached through a function value.
    possible: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SinkInfo {
    taints: BTreeSet<Taint>,
    target: Target,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Summary {
    returns: BTreeSet<Taint>,
    sinks: BTreeMap<SinkKey, SinkInfo>,
}

/// Where the target of each effect instruction is among its popped operands (counted from the
/// first pushed), from the argument order of the builtins behind them. An effect whose target is
/// a handle (a file writer, a database, a socket) is `Computed`.
fn sink_target(op: &Op, artifact: &Artifact, operands: &[Abs]) -> Target {
    let operand = |index: usize| -> Target {
        match operands.get(index) {
            Some(Abs {
                literal: Some(text),
                ..
            }) => Target::Literal(Arc::clone(text)),
            Some(Abs {
                param: Some(param), ..
            }) => Target::Param(*param),
            _ => Target::Computed,
        }
    };
    match op {
        Op::HttpGet => operand(0),
        Op::HttpRequest | Op::HttpRequestWithTimeout | Op::HttpRequestBytes => operand(1),
        Op::ReadText
        | Op::ReadBytes
        | Op::WriteText
        | Op::WriteTextAtomic
        | Op::WriteBytes
        | Op::FileOpenLines
        | Op::FileOpenWriter
        | Op::CsvOpen
        | Op::CsvReadColumns
        | Op::FsWalk
        | Op::ParquetSchema
        | Op::ParquetRows
        | Op::ParquetReadColumns
        | Op::ParquetWriteColumns
        | Op::Parquet(
            ParquetFunction::Schema
            | ParquetFunction::Rows
            | ParquetFunction::ReadColumns
            | ParquetFunction::WriteColumns,
        )
        | Op::Frames(
            FramesFunction::CsvReadColumnsWith
            | FramesFunction::CsvOpenColumns
            | FramesFunction::ParquetRowGroups
            | FramesFunction::ParquetReadColumnsGroups
            | FramesFunction::PickleTextsRange,
        )
        | Op::LogAppend
        | Op::SqliteOpen
        | Op::Fs(_)
        | Op::Environment => operand(0),
        Op::Process(ProcessFunction::Run | ProcessFunction::Start) => operand(0),
        Op::PythonCall(external, _)
        | Op::PythonCallKw(external, _, _)
        | Op::HostCall(external, _) => match artifact.externals.get(*external) {
            Some(external) => {
                Target::Literal(format!("{}:{}", external.module, external.callable).into())
            }
            None => Target::Computed,
        },
        Op::Print
        | Op::PrintErr
        | Op::AssertValues
        | Op::AssertFail { .. }
        | Op::Unwrap
        | Op::UnixTimeMs
        | Op::TimeTodayLocal
        | Op::Sleep
        | Op::Args
        | Op::ArgsFrom
        | Op::StdinReadLine
        | Op::StdinReadAll
        | Op::Process(_)
        | Op::HigherOrder(_)
        | Op::ParallelMap(_) => Target::Nothing,
        _ => Target::Computed,
    }
}

/// What an instruction puts in the message of the error it may raise, which the runtime writes
/// to stderr: the two sides of a failed comparison, the message of a failed `assert`, and the
/// value of an `Err` that is unwrapped. A plain `assert` and an empty `Option` show nothing.
fn shown_in_error(op: &Op, pops_result: bool, operands: &[Abs]) -> Option<BTreeSet<Taint>> {
    let shown = match op {
        // Left, right and whether the comparison held, which is not shown.
        Op::AssertValues => operands.get(..2)?,
        Op::AssertFail {
            operands: sides,
            message,
        } if *sides || *message => operands,
        // An `unwrap` the program has made sure of (a `match` arm, a test) cannot fail.
        Op::Unwrap if pops_result && !operands.iter().all(|result| result.ok) => operands,
        _ => return None,
    };
    Some(Abs::joined(shown).taints)
}

/// Cut a repeated function out of a call path: `[f, g, f, h]` becomes `[f, h]`, so paths stay
/// finite through recursion.
fn cut_cycles(path: Vec<usize>) -> Vec<usize> {
    let mut out: Vec<usize> = Vec::with_capacity(path.len());
    for function in path {
        if let Some(at) = out.iter().position(|seen| *seen == function) {
            out.truncate(at);
        }
        out.push(function);
    }
    out
}

struct Analysis<'a> {
    artifact: &'a Artifact,
    shapes: Vec<Vec<Option<guion_vm_core::StackShape>>>,
    summaries: Vec<Summary>,
    /// Functions the program forms as values (`MakeFn`, `MakeClosure`).
    value_functions: BTreeSet<usize>,
    /// The labels each record holds, at any depth.
    records: HashMap<&'a str, Held>,
}

impl Analysis<'_> {
    /// The taints of the labels these types hold, as read by the instruction at `span`.
    fn held_taints(&self, types: &[Type], span: guion_model::Span) -> BTreeSet<Taint> {
        let mut held = Held::new();
        for ty in types {
            held_by(ty, &self.records, &mut held);
        }
        if held.is_empty() {
            return BTreeSet::new();
        }
        let at = terms::span_text(self.artifact, span);
        held.into_iter()
            .map(|(label, field)| Taint::Label {
                label,
                origin: format!("{field} at {at}").into(),
            })
            .collect()
    }

    fn substitute(taints: &BTreeSet<Taint>, arguments: &[Abs]) -> BTreeSet<Taint> {
        let mut out = BTreeSet::new();
        for taint in taints {
            match taint {
                Taint::Param(index) => {
                    if let Some(argument) = arguments.get(*index) {
                        out.extend(argument.taints.iter().cloned());
                    }
                }
                label => {
                    out.insert(label.clone());
                }
            }
        }
        out
    }

    fn substitute_target(target: &Target, arguments: &[Abs]) -> Target {
        match target {
            Target::Param(index) => match arguments.get(*index) {
                Some(Abs {
                    literal: Some(text),
                    ..
                }) => Target::Literal(Arc::clone(text)),
                Some(Abs {
                    param: Some(param), ..
                }) => Target::Param(*param),
                _ => Target::Computed,
            },
            other => other.clone(),
        }
    }

    fn add_sink(summary: &mut Summary, key: SinkKey, info: SinkInfo) {
        match summary.sinks.get_mut(&key) {
            Some(existing) => {
                existing.taints.extend(info.taints);
                existing.target = existing.target.join(&info.target);
            }
            None => {
                summary.sinks.insert(key, info);
            }
        }
    }

    /// Bring a callee's sinks into the caller's summary, with arguments substituted.
    fn import_sinks(
        &self,
        summary: &mut Summary,
        caller: usize,
        callee: usize,
        arguments: &[Abs],
        possible: bool,
    ) {
        for (key, info) in &self.summaries[callee].sinks {
            let mut path = vec![caller];
            path.extend(key.path.iter().copied());
            let key = SinkKey {
                kind: key.kind,
                function: key.function,
                pc: key.pc,
                path: cut_cycles(path),
                possible: possible || key.possible,
            };
            let info = SinkInfo {
                taints: Self::substitute(&info.taints, arguments),
                target: Self::substitute_target(&info.target, arguments),
            };
            Self::add_sink(summary, key, info);
        }
    }

    /// One function's summary, from the current summaries of everything it calls.
    fn summarise(&self, index: usize) -> Summary {
        let function = &self.artifact.functions[index];
        let shapes = &self.shapes[index];
        let mut summary = Summary::default();
        let code = &function.code;
        if code.is_empty() {
            return summary;
        }
        // One state is kept for every instruction, so they share what they have in common.
        let mut initial_locals = SharedSlots::new(function.local_count, Abs::default());
        for slot in 0..function.parameters.len() {
            let mut local = Abs::default();
            local.taints.insert(Taint::Param(slot));
            local.param = Some(slot);
            initial_locals.set(slot, local);
        }
        type State = (SharedStack<Abs>, SharedSlots<Abs>);
        let mut states: Vec<Option<State>> = vec![None; code.len()];
        states[0] = Some((SharedStack::new(), initial_locals));
        // Earliest first: code is looked at once every way into it from above is known, so a
        // function without loops is walked once.
        let mut pending = BTreeSet::from([0usize]);
        // Where ways meet, and which locals are tested, for what a `Bool` knows there.
        let meetings: BTreeSet<usize> = code
            .iter()
            .filter_map(|instruction| match instruction.op {
                Op::Jump(target) | Op::JumpIfFalse(target) => Some(target),
                _ => None,
            })
            .collect();
        let tested_locals: BTreeSet<usize> = code
            .windows(2)
            .filter_map(|pair| match (&pair[0].op, &pair[1].op) {
                (Op::Load(slot), Op::IsOk) => Some(*slot),
                _ => None,
            })
            .collect();
        while let Some(pc) = pending.pop_first() {
            let Some((mut stack, mut locals)) = states[pc].clone() else {
                continue;
            };
            let Some(shape) = shapes.get(pc).and_then(Option::as_ref) else {
                continue;
            };
            let instruction = &code[pc];
            if stack.len() < shape.pops {
                continue;
            }
            let mut operands: Vec<Abs> = (0..shape.pops).filter_map(|_| stack.pop()).collect();
            operands.reverse();
            let mut successors = Vec::new();
            let mut pushed: Vec<Abs> = Vec::new();
            let joined = Abs::joined(&operands);
            match &instruction.op {
                Op::Const(value) => {
                    let mut tests = <[Facts; 2]>::default();
                    if let guion_model::Value::Bool(value) = value {
                        tests[usize::from(!value)] = Facts::Never;
                    }
                    let literal: Option<Arc<str>> = match value {
                        guion_model::Value::Text(text) => Some(Arc::from(text.as_ref())),
                        guion_model::Value::Int(number) => Some(Arc::from(number.to_string())),
                        _ => None,
                    };
                    pushed.push(Abs {
                        literal,
                        tests,
                        ..Abs::default()
                    });
                }
                Op::Constant(constant) => {
                    let literal = match &constant.value {
                        guion_model::Value::Text(text) => Some(Arc::from(text.as_ref())),
                        _ => None,
                    };
                    pushed.push(Abs {
                        literal,
                        ..Abs::default()
                    });
                }
                Op::Load(slot) => {
                    let mut value = locals.get(*slot).cloned().unwrap_or_default();
                    value.local = Some(*slot);
                    pushed.push(value);
                }
                Op::Store(slot) => {
                    if let Some(value) = operands.first() {
                        let mut value = value.clone();
                        value.local = None;
                        value.tests = Default::default();
                        locals.set(*slot, value);
                        // What a `Bool` still waiting knew about the old value ends here.
                        if stack
                            .from_top()
                            .any(|waiting| waiting.tests.iter().any(|facts| facts.mentions(*slot)))
                        {
                            let mut values: Vec<Abs> = std::iter::from_fn(|| stack.pop()).collect();
                            while let Some(mut waiting) = values.pop() {
                                for facts in &mut waiting.tests {
                                    facts.forget(*slot);
                                }
                                stack.push(waiting);
                            }
                        }
                    }
                }
                Op::IsOk => {
                    let mut value = joined.clone();
                    if let Some(slot) = operands.first().and_then(|result| result.local) {
                        value.tests[1].insert(slot);
                    }
                    pushed.push(value);
                }
                Op::Not => {
                    let mut value = joined.clone();
                    if let Some(test) = operands.first() {
                        value.tests = [test.tests[1].clone(), test.tests[0].clone()];
                    }
                    pushed.push(value);
                }
                Op::ListPushLocal(slot)
                | Op::ListSetLocal(slot)
                | Op::JsonPushLocal(slot)
                | Op::JsonSetLocal(slot)
                | Op::ArraySetLocal(slot)
                | Op::CollectionLocal(_, slot) => {
                    if let Some(mut local) = locals.get(*slot).cloned() {
                        // An item moved out of the collection carries what it holds.
                        if shape.pushes > 0 {
                            pushed.push(local.clone());
                        }
                        local.join(&joined);
                        local.literal = None;
                        local.param = None;
                        locals.set(*slot, local);
                    }
                }
                Op::GetField(record, field) | Op::MapRecordGet(record, field, _) => {
                    let mut value = joined.clone();
                    if let Some(definition) = self.artifact.records.get(*record) {
                        if let Some(field_definition) = definition.fields.get(*field) {
                            let origin: Arc<str> = format!(
                                "{}.{} at {}",
                                definition.name,
                                field_definition.name,
                                terms::span_text(self.artifact, instruction.span)
                            )
                            .into();
                            for label in &field_definition.labels {
                                value.taints.insert(Taint::Label {
                                    label: label.as_str().into(),
                                    origin: Arc::clone(&origin),
                                });
                            }
                        }
                    }
                    pushed.push(value);
                }
                Op::Call(callee, _) => {
                    let mut value = Abs::joined(&[]);
                    if let Some(called) = self.summaries.get(*callee) {
                        value.taints = Self::substitute(&called.returns, &operands);
                    }
                    self.import_sinks(&mut summary, index, *callee, &operands, false);
                    pushed.push(value);
                }
                Op::ParallelMap(callee) => {
                    let spread =
                        vec![joined.clone(); self.artifact.functions[*callee].parameters.len()];
                    let mut value = joined.clone();
                    value
                        .taints
                        .extend(Self::substitute(&self.summaries[*callee].returns, &spread));
                    self.import_sinks(&mut summary, index, *callee, &spread, false);
                    // The values themselves go to the workers.
                    let mut taints = joined.taints.clone();
                    taints.extend(self.held_taints(&shape.operands, instruction.span));
                    for kind in effects::op_effects(&instruction.op) {
                        Self::add_sink(
                            &mut summary,
                            SinkKey {
                                kind,
                                function: index,
                                pc,
                                path: vec![index],
                                possible: false,
                            },
                            SinkInfo {
                                taints: taints.clone(),
                                target: Target::Nothing,
                            },
                        );
                    }
                    pushed.push(value);
                }
                Op::Jump(target) => successors.push(*target),
                Op::JumpIfFalse(target) => {
                    successors.push(*target);
                    successors.push(pc + 1);
                }
                // `?` returns an `Err` from here; only the `Ok` value goes on.
                Op::TryResult => {
                    summary.returns.extend(joined.taints.iter().cloned());
                    pushed.push(joined.clone());
                }
                Op::Return => {
                    if let Some(value) = operands.first() {
                        summary.returns.extend(value.taints.iter().cloned());
                    }
                }
                op => {
                    let mut value = joined.clone();
                    if shape.pops_function {
                        // A call through a function value: any function the program forms as a
                        // value may run, with any of the operands as its arguments.
                        for callee in &self.value_functions {
                            let spread = vec![
                                joined.clone();
                                self.artifact.functions[*callee].parameters.len()
                            ];
                            value.taints.extend(Self::substitute(
                                &self.summaries[*callee].returns,
                                &spread,
                            ));
                            self.import_sinks(&mut summary, index, *callee, &spread, true);
                        }
                    }
                    let kinds = effects::op_effects(op);
                    let mut shown: Vec<(&str, BTreeSet<Taint>)> = Vec::new();
                    if !kinds.is_empty() {
                        let mut taints = joined.taints.clone();
                        taints.extend(self.held_taints(&shape.operands, instruction.span));
                        shown.extend(kinds.iter().map(|kind| (*kind, taints.clone())));
                    }
                    if let Some(mut taints) = shown_in_error(op, shape.pops_result, &operands) {
                        // An `unwrap` shows only the error; the others show their operands.
                        let types = match (op, shape.operands.as_slice()) {
                            (Op::Unwrap, [Type::Result(_, error)]) => {
                                std::slice::from_ref(&**error)
                            }
                            // Both sides have one type; the third operand is not shown.
                            (Op::AssertValues, [left, ..]) => std::slice::from_ref(left),
                            (_, operands) => operands,
                        };
                        taints.extend(self.held_taints(types, instruction.span));
                        shown.push(("output.stderr", taints));
                    }
                    if !leaves_contents(op) && !shape.operands.is_empty() {
                        // What the result's type no longer says it holds goes into the value.
                        let kept = self.held_taints(&shape.results, instruction.span);
                        let used = self.held_taints(&shape.operands, instruction.span);
                        value.taints.extend(used.difference(&kept).cloned());
                    }
                    for (kind, taints) in shown {
                        Self::add_sink(
                            &mut summary,
                            SinkKey {
                                kind,
                                function: index,
                                pc,
                                path: vec![index],
                                possible: false,
                            },
                            SinkInfo {
                                taints,
                                target: sink_target(op, self.artifact, &operands),
                            },
                        );
                    }
                    for _ in 0..shape.pushes {
                        pushed.push(value.clone());
                    }
                }
            }
            if !matches!(
                instruction.op,
                Op::Jump(_) | Op::JumpIfFalse(_) | Op::Return
            ) {
                successors.push(pc + 1);
            }
            for value in pushed {
                stack.push(value);
            }
            // A branch on a `Bool` that says which locals are `Ok` knows it on each way.
            let tested = match instruction.op {
                Op::JumpIfFalse(target) => operands
                    .first()
                    .map(|test| [(target, &test.tests[0]), (pc + 1, &test.tests[1])]),
                _ => None,
            };
            let untested = locals;
            for next in successors {
                if next >= code.len() {
                    continue;
                }
                let mut locals = untested.clone();
                let mut stack = stack.clone();
                if let Some(ways) = &tested {
                    // Both ways may be the same instruction, which then learns nothing.
                    for (way, facts) in ways {
                        let Facts::Known(slots) = facts else {
                            continue;
                        };
                        if *way != next || ways[0].0 == ways[1].0 {
                            continue;
                        }
                        for slot in slots {
                            if let Some(mut local) = locals.get(*slot).cloned() {
                                local.ok = true;
                                locals.set(*slot, local);
                            }
                        }
                    }
                }
                // A `Bool` arriving where ways meet (`and`, `or`) also says what was known on
                // the way it came.
                if meetings.contains(&next) && !stack.is_empty() {
                    if let Some(mut top) = stack.pop() {
                        for slot in &tested_locals {
                            if locals.get(*slot).is_some_and(|local| local.ok) {
                                for facts in &mut top.tests {
                                    facts.insert(*slot);
                                }
                            }
                        }
                        stack.push(top);
                    }
                }
                let changed = match &mut states[next] {
                    None => {
                        states[next] = Some((stack.clone(), locals.clone()));
                        true
                    }
                    Some((old_stack, old_locals)) => {
                        let join = |old: &Abs, new: &Abs| {
                            if old == new {
                                return None;
                            }
                            let mut joined = old.clone();
                            joined.join(new);
                            (joined != *old).then_some(joined)
                        };
                        let stack_changed = old_stack.join(&stack, &join);
                        old_locals.join(&locals, &join) || stack_changed
                    }
                };
                if changed {
                    pending.insert(next);
                }
            }
        }
        summary
    }

    fn run(&mut self) {
        // Bottom-up would need the call graph's components; iterating every function until no
        // summary changes reaches the same fixed point (every step only adds taints and sinks).
        loop {
            let mut changed = false;
            for index in 0..self.artifact.functions.len() {
                let summary = self.summarise(index);
                if summary != self.summaries[index] {
                    self.summaries[index] = summary;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
    }
}

/// The host of a literal URL, as `guion inspect --grants` reports it (lowercased, trailing dot
/// trimmed); a literal that is not a URL with a host is treated as computed.
fn url_host(text: &str) -> Option<String> {
    guion_http::Url::parse(text).ok().and_then(|url| {
        url.host_str()
            .map(|host| host.trim_end_matches('.').to_ascii_lowercase())
    })
}

/// Whether any record field of the program carries a label.
pub(crate) fn declares_labels(artifact: &Artifact) -> bool {
    artifact
        .records
        .iter()
        .any(|record| record.fields.iter().any(|field| !field.labels.is_empty()))
}

/// The flows of a program as surface format 1. A program that declares no labels gets the same
/// surface `guion terms check` builds without flow analysis.
pub(crate) fn surface(program: &terms::Program) -> Result<String, String> {
    if !declares_labels(&program.artifact) {
        return Ok(terms::unlabelled_surface(program));
    }
    let artifact = &program.artifact;
    let shapes = guion_vm_core::stack_shapes(artifact)
        .map_err(|error| format!("error[{}]: {}", error.code, error.message))?;
    let value_functions = artifact
        .functions
        .iter()
        .flat_map(|function| function.code.iter())
        .filter_map(|instruction| match instruction.op {
            Op::MakeFn(target) | Op::MakeClosure(target, _) => Some(target),
            _ => None,
        })
        .collect();
    let mut analysis = Analysis {
        artifact,
        shapes,
        summaries: vec![Summary::default(); artifact.functions.len()],
        value_functions,
        records: record_labels(artifact),
    };
    analysis.run();
    let Some(entry) = artifact
        .functions
        .iter()
        .position(|function| function.name == artifact.entry)
    else {
        return Err(format!(
            "{}: the program has no entry `{}`",
            program.name, artifact.entry
        ));
    };
    let mut flows = BTreeSet::new();
    for (key, info) in &analysis.summaries[entry].sinks {
        let target = match &info.target {
            Target::Nothing => Some(String::new()),
            Target::Literal(text) if key.kind == "network.http" => url_host(text),
            Target::Literal(text) => Some(text.to_string()),
            Target::Param(_) | Target::Computed => None,
        };
        let path = key
            .path
            .iter()
            .map(|index| artifact.functions[*index].name.clone())
            .collect::<Vec<_>>();
        let span = terms::span_text(artifact, artifact.functions[key.function].code[key.pc].span);
        let confidence = if key.possible { "possible" } else { "proven" };
        let mut labels: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        for taint in &info.taints {
            if let Taint::Label { label, origin } = taint {
                labels.entry(label).or_default().insert(origin);
            }
        }
        let target = if terms::kind_has_target(key.kind) {
            target.filter(|text| !text.is_empty())
        } else {
            Some(String::new())
        };
        if labels.is_empty() {
            flows.insert(
                terms::flow_json(None, key.kind, target.as_deref(), confidence, &path, &span)
                    .to_string(),
            );
        }
        for (label, origins) in labels {
            let mut flow = terms::flow_json(
                Some(label),
                key.kind,
                target.as_deref(),
                confidence,
                &path,
                &span,
            );
            flow["origins"] = guion_json::json!(origins.into_iter().collect::<Vec<_>>());
            flows.insert(flow.to_string());
        }
    }
    let flows = flows
        .into_iter()
        .map(|flow| guion_json::from_str(&flow).expect("a flow just written"))
        .collect();
    let mut surface: guion_json::Value = guion_json::from_str(&terms::surface_json(
        "guion",
        &program.name,
        &program.digest,
        flows,
    ))
    .expect("a surface just written");
    // Labels were tracked: a flow with `data: null` carries no labelled data.
    surface["subject"]["labels_tracked"] = guion_json::Value::Bool(true);
    Ok(surface.to_string())
}

/// `guion inspect --flows [--json] PATH`.
pub(crate) fn inspect(args: &[String]) -> Result<std::process::ExitCode, String> {
    let json = args.iter().any(|argument| argument == "--json");
    let paths = args
        .iter()
        .filter(|argument| !argument.starts_with("--"))
        .collect::<Vec<_>>();
    let [path] = paths.as_slice() else {
        return Err("usage: guion inspect --flows [--json] PATH".to_owned());
    };
    let program = terms::load_program(path)?;
    let surface = surface(&program)?;
    if json {
        println!("{surface}");
        return Ok(std::process::ExitCode::SUCCESS);
    }
    let value: guion_json::Value =
        guion_json::from_str(&surface).map_err(|error| error.to_string())?;
    if declares_labels(&program.artifact) {
        println!(
            "flows of {} (static; labels from record fields):",
            program.name
        );
    } else {
        println!(
            "flows of {} (static; it declares no labels, so no flow carries one):",
            program.name
        );
    }
    for flow in value["flows"].as_array().into_iter().flatten() {
        let data = flow["data"].as_str().unwrap_or("unlabelled data");
        let verb = if flow["confidence"] == "possible" {
            "may reach"
        } else {
            "reaches"
        };
        let sink = &flow["sink"];
        let mut target = sink["target"].as_str().unwrap_or_default().to_owned();
        if sink["computed"] == true {
            target = "(target computed while running)".to_owned();
        }
        let path = flow["path"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(guion_json::Value::as_str)
            .collect::<Vec<_>>()
            .join(" > ");
        println!(
            "  {data} {verb} {} {target}",
            sink["kind"].as_str().unwrap_or_default()
        );
        println!(
            "    through {path}, at {}",
            flow["span"].as_str().unwrap_or_default()
        );
        for origin in flow["origins"].as_array().into_iter().flatten() {
            println!("    read from {}", origin.as_str().unwrap_or_default());
        }
    }
    Ok(std::process::ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cycles_are_cut_from_paths() {
        assert_eq!(cut_cycles(vec![1, 2, 1, 3]), vec![1, 3]);
        assert_eq!(cut_cycles(vec![1, 2, 3]), vec![1, 2, 3]);
        assert_eq!(cut_cycles(vec![4, 4]), vec![4]);
    }

    #[test]
    fn an_instruction_without_a_rule_keeps_every_label() {
        let label = Taint::Label {
            label: "youth_record".into(),
            origin: "Participant.first_name at main.gu:3:5".into(),
        };
        let labelled = Abs {
            taints: BTreeSet::from([label.clone()]),
            literal: Some("x".into()),
            ..Abs::default()
        };
        let joined = Abs::joined(&[Abs::default(), labelled]);
        assert!(joined.taints.contains(&label));
        assert_eq!(joined.literal, None);
    }
}
