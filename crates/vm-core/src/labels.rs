//! Data labels: what each instruction does with the labels its operands carry, and the state that
//! follows them while a program runs under data terms. See `docs/terms.md`.
//!
//! Two readers share the rules here, so they cannot drift apart. `guion terms check` (the flow
//! analysis in `crates/cli/src/flows.rs`) joins them over every path a program could take; a run
//! with terms applies them to the one path it does take. A rule that is missing for an instruction
//! is the sound default in both: its result carries every label of everything it took.
//!
//! At run time each value on the stack and in a local has one set of labels, named by a small
//! number (`LabelSet`, 0 for none), kept beside the values in [`FrameLabels`]. A list, a map, a
//! record or a function value has one set for the whole. The fields a record declares as labelled
//! are not in its set: they are known from its type, and added where a field is read, where the
//! value reaches an effect or an error's text, and where an instruction makes from it something of
//! another type.

use crate::StackShape;
use guion_model::{
    Artifact, CollectionFunction, FramesFunction, FsFunction, HigherOrderKind, HttpStreamFunction,
    NetFunction, Op, ParquetFunction, ProcessFunction, RuntimeError, Span, TlsFunction, Type,
    Value,
};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

// What instructions do -----------------------------------------------------------------------

/// Every effect string an instruction can have, sorted. The `terms` package keeps the same list;
/// a test compares them.
pub const EFFECT_KINDS: &[&str] = &[
    "clock.read",
    "clock.sleep",
    "concurrency.parallel",
    "filesystem.read",
    "filesystem.write",
    "host.call",
    "network.http",
    "network.socket",
    "output.stderr",
    "output.write",
    "process.arguments",
    "process.environment",
    "process.signals",
    "process.spawn",
    "process.stdin",
    "python.opaque",
];

/// The effects one instruction has where it runs. Calls and function values carry their
/// callee's effects; the inspector joins those along the call graph.
pub fn op_effects(op: &Op) -> &'static [&'static str] {
    match op {
        Op::HigherOrder(HigherOrderKind::ParallelMap | HigherOrderKind::TryParallelMap)
        | Op::ParallelMap(_) => &["concurrency.parallel"],
        Op::Print => &["output.write"],
        Op::PrintErr => &["output.stderr"],
        Op::ReadText
        | Op::ReadBytes
        | Op::FsWalk
        | Op::FileOpenLines
        | Op::CsvOpen
        | Op::CsvReadColumns
        | Op::ParquetSchema
        | Op::ParquetRows
        | Op::ParquetReadColumns
        | Op::Parquet(
            ParquetFunction::Schema | ParquetFunction::Rows | ParquetFunction::ReadColumns,
        )
        | Op::Frames(
            FramesFunction::CsvReadColumnsWith
            | FramesFunction::CsvOpenColumns
            | FramesFunction::ParquetRowGroups
            | FramesFunction::ParquetReadColumnsGroups
            | FramesFunction::PickleTextsRange
            | FramesFunction::SqliteQueryColumns,
        ) => &["filesystem.read"],
        Op::Fs(function) => match (function.writes(), function.also_reads()) {
            (true, true) => &["filesystem.read", "filesystem.write"],
            (true, false) => &["filesystem.write"],
            (false, _) => &["filesystem.read"],
        },
        Op::WriteText
        | Op::WriteTextAtomic
        | Op::WriteBytes
        | Op::FileOpenWriter
        | Op::FileWrite
        | Op::FileCloseWriter
        | Op::ParquetWriteColumns
        | Op::Parquet(ParquetFunction::WriteColumns)
        | Op::Frames(
            FramesFunction::FileWriteBytes
            | FramesFunction::FileCreatePiece
            | FramesFunction::FileFinishPiece
            | FramesFunction::SqliteInsertColumns,
        ) => &["filesystem.write"],
        Op::Net(_) | Op::Tls(_) => &["network.socket"],
        // What is written to a started command goes to that command.
        Op::Process(ProcessFunction::Run | ProcessFunction::Start | ProcessFunction::Write) => {
            &["process.spawn"]
        }
        Op::Process(ProcessFunction::SignalPoll | ProcessFunction::StopRequested) => {
            &["process.signals"]
        }
        Op::Args | Op::ArgsFrom => &["process.arguments"],
        Op::StdinReadLine | Op::StdinReadAll => &["process.stdin"],
        Op::Environment => &["process.environment"],
        // A SQLite database is a file: opening it can create and write it, a statement or
        // transaction that changes it writes, and a query reads.
        Op::SqliteOpen => &["filesystem.read", "filesystem.write"],
        Op::SqliteExecute | Op::SqliteBegin | Op::SqliteCommit | Op::SqliteRollback => {
            &["filesystem.write"]
        }
        Op::SqliteQuery | Op::SqliteBeginRead => &["filesystem.read"],
        Op::LogAppend => &["filesystem.write", "output.write"],
        Op::UnixTimeMs | Op::TimeTodayLocal => &["clock.read"],
        Op::Sleep => &["clock.sleep"],
        Op::HttpGet
        | Op::HttpRequest
        | Op::HttpRequestWithTimeout
        | Op::HttpRequestBytes
        | Op::HttpStream(_) => &["network.http"],
        Op::PythonCall(..) | Op::PythonCallKw(..) => &["python.opaque"],
        Op::HostCall(..) => &["host.call"],
        _ => &[],
    }
}

/// Where among an effect's operands the place it goes to is named.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EffectTarget {
    /// The effect has no target (printing, the clock).
    Nothing,
    /// The operand of this index (counted from the first pushed) is the target itself.
    Operand(usize),
    /// The operand of this index is something opened earlier: a file writer, a database, a
    /// socket, a started command.
    Handle(usize),
    /// The function an `extern` declaration of this index names.
    External(usize),
}

/// The targets of `op` as an effect of `kind`: one, or two where the instruction changes two
/// places (renaming a file).
pub fn effect_targets(op: &Op, kind: &str) -> Vec<EffectTarget> {
    use EffectTarget::{External, Handle, Nothing, Operand};
    if matches!(kind, "output.write" | "output.stderr") {
        return vec![Nothing];
    }
    let target = match op {
        Op::HttpGet => Operand(0),
        Op::HttpRequest
        | Op::HttpRequestWithTimeout
        | Op::HttpRequestBytes
        | Op::HttpStream(HttpStreamFunction::Open) => Operand(1),
        // The functions that make one file from another name it second.
        Op::Fs(function) if function.also_reads() => {
            Operand(usize::from(kind == "filesystem.write"))
        }
        Op::Fs(FsFunction::Copy | FsFunction::MakeLink) => Operand(1),
        Op::Fs(FsFunction::Rename) => return vec![Operand(0), Operand(1)],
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
            | FramesFunction::PickleTextsRange
            | FramesFunction::FileCreatePiece,
        )
        | Op::LogAppend
        | Op::SqliteOpen
        | Op::Fs(_)
        | Op::Environment => Operand(0),
        Op::Process(ProcessFunction::Run | ProcessFunction::Start) => Operand(0),
        Op::Process(ProcessFunction::Write) => Handle(0),
        Op::Net(NetFunction::TcpConnect | NetFunction::TcpListen | NetFunction::UdpBind) => {
            Operand(0)
        }
        Op::Net(NetFunction::UdpSendTo) => Operand(1),
        Op::Tls(TlsFunction::Connect | TlsFunction::ConnectIdentity) => Operand(0),
        Op::PythonCall(external, _)
        | Op::PythonCallKw(external, _, _)
        | Op::HostCall(external, _) => External(*external),
        Op::UnixTimeMs
        | Op::TimeTodayLocal
        | Op::Sleep
        | Op::Args
        | Op::ArgsFrom
        | Op::StdinReadLine
        | Op::StdinReadAll
        | Op::Process(_)
        | Op::HigherOrder(_)
        | Op::ParallelMap(_) => Nothing,
        // A file writer, a database, a socket: what it was opened on is the target.
        _ => Handle(0),
    };
    vec![target]
}

/// What an instruction does with labels. The default, `Join`, is sound for every instruction: what
/// it pushes carries the labels of everything it popped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transfer {
    Join,
    /// Pushes what a local holds.
    Load(usize),
    /// Keeps a value in a local.
    Store(usize),
    /// Changes the collection a local holds, in place, and may push an item moved out of it.
    UpdateLocal(usize),
    /// Reads a field of a record: the field's own labels are added.
    ReadField {
        record: usize,
        field: usize,
    },
    /// Calls a function of the program by its index.
    Call(usize),
    /// Calls a function value with this many arguments; the value is on top.
    CallValue(usize),
    Jump,
    Branch,
    Return,
    /// `?`: leaves the function with an `Err`, or pushes the `Ok` value.
    Try,
    /// Folds a list: what one call returns is an argument of the next.
    Fold,
}

pub fn transfer(op: &Op) -> Transfer {
    match op {
        Op::Load(slot) => Transfer::Load(*slot),
        Op::Store(slot) => Transfer::Store(*slot),
        Op::ListPushLocal(slot)
        | Op::ListSetLocal(slot)
        | Op::JsonPushLocal(slot)
        | Op::JsonSetLocal(slot)
        | Op::ArraySetLocal(slot)
        | Op::CollectionLocal(_, slot) => Transfer::UpdateLocal(*slot),
        Op::GetField(record, field) | Op::MapRecordGet(record, field, _) => Transfer::ReadField {
            record: *record,
            field: *field,
        },
        Op::Call(callee, _) => Transfer::Call(*callee),
        Op::CallFn(arguments) => Transfer::CallValue(*arguments),
        Op::Jump(_) => Transfer::Jump,
        Op::JumpIfFalse(_) => Transfer::Branch,
        Op::Return => Transfer::Return,
        Op::TryResult => Transfer::Try,
        Op::HigherOrder(HigherOrderKind::FoldList) => Transfer::Fold,
        _ => Transfer::Join,
    }
}

/// The function an instruction names outright and calls with items of a list it takes.
pub fn item_callee(op: &Op) -> Option<usize> {
    match op {
        Op::ParallelMap(callee)
        | Op::SortBy(callee)
        | Op::SortByKey(callee)
        | Op::SortByIntKey(callee)
        | Op::MergeSortedByIntKey(callee) => Some(*callee),
        _ => None,
    }
}

/// Whether an instruction puts a value into a channel, or takes one out. What goes in one end comes
/// out of every other hold of the channel, so it is followed apart from the values.
pub fn sends_to_channel(op: &Op) -> bool {
    matches!(op, Op::ChannelSend)
}

pub fn receives_from_channel(op: &Op) -> bool {
    matches!(op, Op::ChannelReceive | Op::FirstReady(_))
}

/// Whether an instruction's result says nothing about what its operands hold: a length, a test
/// of presence, a map's keys. Also the calls, whose callees are looked at with their own
/// parameters' types, and the instructions that only make a function value.
pub fn leaves_contents(op: &Op) -> bool {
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

/// What the text of an error an instruction raises can say about its operands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorText {
    /// Nothing: the text is the same whatever the operands are.
    Fixed,
    /// The first two operands (a failed comparison); the third is only whether it held.
    Sides,
    /// Every operand: the message of an `assert`, with the two sides before it.
    Operands,
    /// The error of a `Result` that is unwrapped.
    Unwrapped,
    /// Anything about the operands. The flow analysis does not report these texts, so a run
    /// withholds them without counting it as a refusal.
    Unknown,
}

pub fn error_text(op: &Op, pops_result: bool) -> ErrorText {
    match op {
        Op::AssertValues => ErrorText::Sides,
        Op::AssertFail {
            operands, message, ..
        } if *operands || *message => ErrorText::Operands,
        Op::AssertFail { .. } | Op::Assert => ErrorText::Fixed,
        Op::Unwrap if pops_result => ErrorText::Unwrapped,
        Op::Unwrap => ErrorText::Fixed,
        _ => ErrorText::Unknown,
    }
}

// What types hold ----------------------------------------------------------------------------

/// Labels a type holds, each with the `Record.field` that carries it.
pub type Held = BTreeSet<(Arc<str>, Arc<str>)>;

/// Add the labels of every record a value of this type can hold.
pub fn held_by(ty: &Type, records: &HashMap<String, Held>, held: &mut Held) {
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
pub fn record_labels(artifact: &Artifact) -> HashMap<String, Held> {
    let mut records: HashMap<String, Held> = HashMap::new();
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
            let known = records.entry(record.name.to_string()).or_default();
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

/// Whether any record field of the program carries a label.
pub fn declares_labels(artifact: &Artifact) -> bool {
    artifact
        .records
        .iter()
        .any(|record| record.fields.iter().any(|field| !field.labels.is_empty()))
}

/// `file:line:column` of a span, with the source name the artifact records.
pub fn span_text(artifact: &Artifact, span: Span) -> String {
    let source = artifact
        .sources
        .get(span.source_id as usize)
        .map(String::as_str)
        .unwrap_or("?");
    format!("{source}:{}:{}", span.line, span.column)
}

// The rules ----------------------------------------------------------------------------------

/// One `permit` or `forbid` of a terms file, as the `terms` package's `rules_json` writes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LabelRule {
    pub forbid: bool,
    /// The label it is about; `None` for any data.
    pub data: Option<String>,
    pub kind: String,
    /// The one place it is about, empty for every place of the kind. Hosts are already in the
    /// form [`place_host`] gives.
    pub host: String,
    pub path: String,
    pub command: String,
    pub because: String,
}

impl LabelRule {
    pub fn names_a_place(&self) -> bool {
        !(self.host.is_empty() && self.path.is_empty() && self.command.is_empty())
    }

    /// Whether the rule covers `target`, by the comparison `guion terms check` makes. A run
    /// compares files by what their paths resolve to instead.
    pub fn covers(&self, target: &str) -> bool {
        (self.host.is_empty() || place_host(target) == self.host)
            && (self.path.is_empty() || self.path == target)
            && (self.command.is_empty() || self.command == target)
    }
}

/// The host in a host name, a `host:port` or a URL, lowercased and without a trailing dot: what
/// `tu_host` in the `terms` package gives.
pub fn place_host(text: &str) -> String {
    let mut rest = text.trim();
    if let Some((_, after)) = rest.split_once("://") {
        rest = after;
    }
    for stop in ['/', '?', '#'] {
        rest = rest.split(stop).next().unwrap_or(rest);
    }
    if let Some((_, after)) = rest.split_once('@') {
        rest = after;
    }
    if let Some(inside) = rest.strip_prefix('[') {
        rest = inside.split_once(']').map_or(rest, |(host, _)| host);
    } else if rest.matches(':').count() == 1 {
        rest = rest.split(':').next().unwrap_or(rest);
    }
    let lowered = rest.to_lowercase();
    lowered
        .strip_suffix('.')
        .map(str::to_owned)
        .unwrap_or(lowered)
}

/// The rules of one terms file, in the order they are written.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LabelRules {
    pub owner: String,
    pub rules: Vec<LabelRule>,
}

/// What the rules say about some data going to some place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict<'a> {
    Allowed,
    Forbidden(&'a LabelRule),
    /// No rule permits it, and the data is labelled or a rule about any data names the kind.
    NotCovered,
}

impl LabelRules {
    /// The rules as `rules_json` of the `terms` package writes them (`guion terms rules FILE`).
    pub fn from_json(text: &str) -> Result<LabelRules, String> {
        let value: guion_json::Value =
            guion_json::from_str(text).map_err(|error| format!("not a list of rules: {error}"))?;
        let field = |item: &guion_json::Value, name: &str| -> Result<String, String> {
            item[name]
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| format!("a rule has no text `{name}`"))
        };
        if value["rules_format"].as_i64() != Some(1) {
            return Err("not rules format 1; make it with `guion terms rules`".to_owned());
        }
        let mut rules = Vec::new();
        for item in value["rules"]
            .as_array()
            .ok_or("there is no list of rules")?
        {
            let kind = field(item, "to_kind")?;
            if !EFFECT_KINDS.contains(&kind.as_str()) {
                return Err(format!("a rule is about the unknown kind `{kind}`"));
            }
            let forbid = match field(item, "kind")?.as_str() {
                "forbid" => true,
                "permit" => false,
                other => return Err(format!("a rule is a `{other}`, not a permit or a forbid")),
            };
            let data = field(item, "data")?;
            rules.push(LabelRule {
                forbid,
                data: (data != "*").then_some(data),
                kind,
                host: field(item, "host")?,
                path: field(item, "path")?,
                command: field(item, "command")?,
                because: field(item, "because")?,
            });
        }
        Ok(LabelRules {
            owner: field(&value, "owner")?,
            rules,
        })
    }

    /// What the rules say about data with this label (or with none) going to a place of this kind,
    /// in the order `check_flow` of the `terms` package looks: a `forbid` that matches, then a
    /// `permit` that matches, then whether the data is covered at all. `covers` says whether a rule
    /// that names a place is about this one.
    pub fn decide(
        &self,
        label: Option<&str>,
        kind: &str,
        covers: &mut dyn FnMut(&LabelRule) -> bool,
    ) -> Verdict<'_> {
        let mut permitted = false;
        let mut any_data = false;
        for rule in self.rules.iter().filter(|rule| rule.kind == kind) {
            any_data |= rule.data.is_none();
            if rule.data.is_some() && rule.data.as_deref() != label {
                continue;
            }
            if permitted && !rule.forbid {
                continue;
            }
            if rule.names_a_place() && !covers(rule) {
                continue;
            }
            if rule.forbid {
                return Verdict::Forbidden(rule);
            }
            permitted = true;
        }
        if permitted || (label.is_none() && !any_data) {
            Verdict::Allowed
        } else {
            Verdict::NotCovered
        }
    }
}

// Sets of labels -----------------------------------------------------------------------------

/// A set of labels, by its number in the run's table. 0 is the empty set.
pub type LabelSet = u32;

pub const NO_LABELS: LabelSet = 0;

/// One label with where it was read.
type Mark = (Arc<str>, Arc<str>);

#[derive(Clone, Debug)]
struct SetTable {
    marks: Vec<Mark>,
    mark_numbers: HashMap<Mark, u32>,
    sets: Vec<Arc<[u32]>>,
    set_numbers: HashMap<Arc<[u32]>, LabelSet>,
}

impl SetTable {
    fn new() -> Self {
        let empty: Arc<[u32]> = Arc::from([]);
        SetTable {
            marks: Vec::new(),
            mark_numbers: HashMap::new(),
            sets: vec![Arc::clone(&empty)],
            set_numbers: HashMap::from([(empty, NO_LABELS)]),
        }
    }

    fn of(&mut self, marks: impl IntoIterator<Item = Mark>) -> LabelSet {
        let mut numbers: Vec<u32> = marks
            .into_iter()
            .map(|mark| {
                if let Some(number) = self.mark_numbers.get(&mark) {
                    return *number;
                }
                let number = self.marks.len() as u32;
                self.marks.push(mark.clone());
                self.mark_numbers.insert(mark, number);
                number
            })
            .collect();
        numbers.sort_unstable();
        numbers.dedup();
        self.number(numbers)
    }

    fn number(&mut self, numbers: Vec<u32>) -> LabelSet {
        let set: Arc<[u32]> = numbers.into();
        if let Some(known) = self.set_numbers.get(&set) {
            return *known;
        }
        let number = self.sets.len() as LabelSet;
        self.sets.push(Arc::clone(&set));
        self.set_numbers.insert(set, number);
        number
    }

    fn union(&mut self, left: LabelSet, right: LabelSet) -> LabelSet {
        let mut numbers: Vec<u32> = self.sets[left as usize]
            .iter()
            .chain(self.sets[right as usize].iter())
            .copied()
            .collect();
        numbers.sort_unstable();
        numbers.dedup();
        self.number(numbers)
    }
}

// The plan of a program ----------------------------------------------------------------------

/// One instruction's transfer, worked out before the program runs.
#[derive(Clone, Copy, Debug)]
struct Step {
    transfer: Transfer,
    text: ErrorText,
    effect: bool,
    pops: u32,
    pushes: u32,
    /// Labels the result gains: a field's own, or those the operands' types hold and the result's
    /// type no longer says.
    adds: LabelSet,
    /// The labels held by the types of what the instruction hands on or could show in an error.
    held: LabelSet,
}

impl Default for Step {
    fn default() -> Self {
        Step {
            transfer: Transfer::Join,
            text: ErrorText::Fixed,
            effect: false,
            pops: 0,
            pushes: 0,
            adds: NO_LABELS,
            held: NO_LABELS,
        }
    }
}

/// Something a program opened, by what the program holds to use it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum HandleKey {
    Socket(i64),
    /// An HTTP response being read.
    HttpStream(i64),
    /// A started command, by the instance that started it.
    Command(u64, i64),
    Resource(String, u64, u64),
}

/// The transfer of every instruction of a program, with the rules it runs under and the table of
/// label sets. Shared by a run and every task and worker it starts.
#[derive(Debug)]
pub struct LabelPlan {
    functions: Arc<Vec<Vec<Step>>>,
    /// How many parameters and locals each function has.
    frames: Arc<Vec<(usize, usize)>>,
    /// The labels each function's result type holds.
    results: Arc<Vec<LabelSet>>,
    pub rules: Arc<LabelRules>,
    table: Mutex<SetTable>,
    /// What each open handle was opened on.
    opened: Mutex<HashMap<HandleKey, String>>,
    /// The refusal that stopped the run, for every task and worker still running.
    refused: AtomicBool,
    refusal: Mutex<Option<RuntimeError>>,
    instances: AtomicU64,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl LabelPlan {
    pub fn new(artifact: &Artifact, rules: Arc<LabelRules>) -> Result<LabelPlan, RuntimeError> {
        let shapes = crate::stack_shapes(artifact)?;
        let records = record_labels(artifact);
        let mut table = SetTable::new();
        let mut functions = Vec::with_capacity(artifact.functions.len());
        for (function, shapes) in artifact.functions.iter().zip(&shapes) {
            functions.push(
                function
                    .code
                    .iter()
                    .zip(shapes)
                    .map(|(instruction, shape)| match shape {
                        Some(shape) => step(artifact, &records, &mut table, instruction, shape),
                        None => Step::default(),
                    })
                    .collect::<Vec<_>>(),
            );
        }
        let results = artifact
            .functions
            .iter()
            .map(|function| {
                let mut held = Held::new();
                held_by(&function.result, &records, &mut held);
                table.of(held)
            })
            .collect();
        // A call the interpreter answers without a frame runs the callee's one operation.
        for index in 0..functions.len() {
            for pc in 0..functions[index].len() {
                if let Transfer::Call(callee) = functions[index][pc].transfer {
                    if crate::forwarded_host_operation(&artifact.functions[callee]).is_some() {
                        let operation = artifact.functions[callee].parameters.len();
                        functions[index][pc].adds = functions[callee][operation].adds;
                    }
                }
            }
        }
        Ok(LabelPlan {
            functions: Arc::new(functions),
            frames: Arc::new(
                artifact
                    .functions
                    .iter()
                    .map(|function| (function.parameters.len(), function.local_count))
                    .collect(),
            ),
            results: Arc::new(results),
            rules,
            table: Mutex::new(table),
            opened: Mutex::new(HashMap::new()),
            refused: AtomicBool::new(false),
            refusal: Mutex::new(None),
            instances: AtomicU64::new(0),
        })
    }

    /// The same program under the same rules for another run of its own.
    pub fn fresh(&self) -> LabelPlan {
        LabelPlan {
            functions: Arc::clone(&self.functions),
            frames: Arc::clone(&self.frames),
            results: Arc::clone(&self.results),
            rules: Arc::clone(&self.rules),
            table: Mutex::new(lock(&self.table).clone()),
            opened: Mutex::new(HashMap::new()),
            refused: AtomicBool::new(false),
            refusal: Mutex::new(None),
            instances: AtomicU64::new(0),
        }
    }

    /// The set of these labels, each with where the data came from.
    pub fn set_of(&self, marks: impl IntoIterator<Item = (Arc<str>, Arc<str>)>) -> LabelSet {
        lock(&self.table).of(marks)
    }

    /// The labels of a set in order, each with the places it was read.
    pub fn labels(&self, set: LabelSet) -> BTreeMap<Arc<str>, BTreeSet<Arc<str>>> {
        let table = lock(&self.table);
        let mut labels: BTreeMap<Arc<str>, BTreeSet<Arc<str>>> = BTreeMap::new();
        for number in table.sets[set as usize].iter() {
            let (label, origin) = &table.marks[*number as usize];
            labels
                .entry(Arc::clone(label))
                .or_default()
                .insert(Arc::clone(origin));
        }
        labels
    }

    /// The labels the result type of a function holds.
    pub fn result_holds(&self, function: usize) -> LabelSet {
        self.results[function]
    }

    pub fn note_opened(&self, handle: HandleKey, target: String) {
        lock(&self.opened).insert(handle, target);
    }

    pub fn opened_on(&self, handle: &HandleKey) -> Option<String> {
        lock(&self.opened).get(handle).cloned()
    }

    /// A new run begins: nothing is refused and nothing is open.
    pub fn begin(&self) {
        self.refused.store(false, Ordering::Release);
        *lock(&self.refusal) = None;
        lock(&self.opened).clear();
    }

    /// An effect was refused; the first refusal is the one the run ends with.
    pub fn refuse(&self, error: &RuntimeError) {
        lock(&self.refusal).get_or_insert_with(|| error.clone());
        self.refused.store(true, Ordering::Release);
    }

    pub fn is_refused(&self) -> bool {
        self.refused.load(Ordering::Acquire)
    }

    pub fn refusal(&self) -> Option<RuntimeError> {
        if self.is_refused() {
            lock(&self.refusal).clone()
        } else {
            None
        }
    }
}

/// The transfer of one instruction.
fn step(
    artifact: &Artifact,
    records: &HashMap<String, Held>,
    table: &mut SetTable,
    instruction: &guion_model::Instruction,
    shape: &StackShape,
) -> Step {
    let op = &instruction.op;
    let at = |held: Held| {
        let at = span_text(artifact, instruction.span);
        held.into_iter()
            .map(move |(label, field)| (label, Arc::from(format!("{field} at {at}"))))
    };
    let hold = |types: &[Type]| {
        let mut held = Held::new();
        for ty in types {
            held_by(ty, records, &mut held);
        }
        held
    };
    let transfer = transfer(op);
    let text = error_text(op, shape.pops_result);
    let effect = !op_effects(op).is_empty();
    let adds = match transfer {
        Transfer::ReadField { record, field } => {
            let definition = &artifact.records[record];
            let field = &definition.fields[field];
            let origin: Arc<str> = format!(
                "{}.{} at {}",
                definition.name,
                field.name,
                span_text(artifact, instruction.span)
            )
            .into();
            table.of(field
                .labels
                .iter()
                .map(|label| (Arc::from(label.as_str()), Arc::clone(&origin))))
        }
        Transfer::Join | Transfer::Fold if !leaves_contents(op) => {
            // What the result's type no longer says it holds goes into the value.
            let kept = hold(&shape.results);
            let used = hold(&shape.operands);
            table.of(at(used.difference(&kept).cloned().collect()))
        }
        _ => NO_LABELS,
    };
    let shown: &[Type] = match (text, shape.operands.as_slice()) {
        // An `unwrap` shows only the error; both sides of a comparison have one type.
        (ErrorText::Unwrapped, [Type::Result(_, error)]) => std::slice::from_ref(&**error),
        (ErrorText::Sides, [left, ..]) => std::slice::from_ref(left),
        (_, operands) => operands,
    };
    Step {
        transfer,
        text,
        effect,
        pops: shape.pops as u32,
        pushes: shape.pushes as u32,
        adds,
        held: table.of(at(hold(shown))),
    }
}

// Following labels ---------------------------------------------------------------------------

/// The labels of one frame's values: its locals', then its stack's.
#[derive(Debug, Default)]
pub struct FrameLabels {
    cells: Vec<LabelSet>,
    locals: usize,
    /// The instruction that is running, whose effect on the labels is applied when the next one is
    /// reached: an instruction that has to wait is run again from its operands.
    pending: Option<usize>,
}

impl FrameLabels {
    fn top(&self, count: usize) -> &[LabelSet] {
        let from = self.cells.len().saturating_sub(count).max(self.locals);
        &self.cells[from..]
    }

    /// Forget the instruction that is running: it could not finish and will be run again.
    pub fn retry(&mut self) {
        self.pending = None;
    }
}

/// What a run of nested frames puts back when it ends.
#[derive(Clone, Copy, Debug)]
pub struct Outer {
    at: (usize, usize),
    current: LabelSet,
    gathered: LabelSet,
}

/// The labels whose data the text of an error may say something about.
#[derive(Clone, Copy, Debug)]
pub struct Showing {
    labels: LabelSet,
    /// The flow analysis reports this text as a flow to standard error.
    reported: bool,
}

/// The labels a task or worker begins with: its function's arguments carry everything the
/// instruction that started it took.
#[derive(Clone, Debug)]
pub struct LabelCarrier {
    plan: Arc<LabelPlan>,
    labels: LabelSet,
}

impl LabelCarrier {
    pub fn state(&self) -> Box<LabelState> {
        let mut state = LabelState::new(Arc::clone(&self.plan));
        state.current = self.labels;
        Box::new(state)
    }
}

/// What one instance follows labels with.
#[derive(Debug)]
pub struct LabelState {
    plan: Arc<LabelPlan>,
    /// This instance, among the tasks and workers of one run.
    instance: u64,
    unions: HashMap<(LabelSet, LabelSet), LabelSet>,
    // Kept boxed: a frame holds its labels boxed, and reuse keeps the allocation.
    #[allow(clippy::vec_box)]
    free: Vec<Box<FrameLabels>>,
    /// The function and instruction that is running.
    at: (usize, usize),
    /// The labels of everything the running instruction took.
    current: LabelSet,
    /// Labels its result gains from outside the stack: returned by functions it called, taken out of
    /// a channel, brought by a task.
    gathered: LabelSet,
    /// What the function that is returning returns.
    leaving: LabelSet,
    /// What the call that just returned gave its caller.
    returned: Option<LabelSet>,
    /// The labels of an entry point's arguments, given by the embedder.
    arguments: Option<Vec<LabelSet>>,
    showing: Option<Showing>,
    /// Where the effect that is about to run goes, for the handle it may give back.
    pub opening: Option<String>,
}

impl LabelState {
    pub fn new(plan: Arc<LabelPlan>) -> LabelState {
        let instance = plan.instances.fetch_add(1, Ordering::Relaxed);
        LabelState {
            plan,
            instance,
            unions: HashMap::new(),
            free: Vec::new(),
            at: (0, 0),
            current: NO_LABELS,
            gathered: NO_LABELS,
            leaving: NO_LABELS,
            returned: None,
            arguments: None,
            showing: None,
            opening: None,
        }
    }

    /// What a task or worker started by the instruction that is running takes with it.
    pub fn carried(&self) -> LabelCarrier {
        LabelCarrier {
            plan: Arc::clone(&self.plan),
            labels: self.current,
        }
    }

    /// A run from outside begins, with these labels on its arguments (none when empty).
    pub fn begin(&mut self, arguments: Vec<LabelSet>) {
        self.plan.begin();
        self.at = (0, 0);
        self.current = NO_LABELS;
        self.gathered = NO_LABELS;
        self.showing = None;
        self.opening = None;
        self.arguments = Some(arguments);
    }

    pub fn plan(&self) -> &Arc<LabelPlan> {
        &self.plan
    }

    /// How many parameters and locals each function has.
    #[inline]
    pub fn functions(&self) -> &[(usize, usize)] {
        &self.plan.frames
    }

    pub fn instance(&self) -> u64 {
        self.instance
    }

    /// The labels of everything the running instruction took.
    pub fn current(&self) -> LabelSet {
        self.current
    }

    /// The labels gathered so far: at the end of a task, those of what it returned.
    pub fn gathered(&self) -> LabelSet {
        self.gathered
    }

    /// Add labels to the result of the running instruction.
    pub fn gather(&mut self, labels: LabelSet) {
        self.gathered = self.union(self.gathered, labels);
    }

    #[inline]
    pub fn union(&mut self, left: LabelSet, right: LabelSet) -> LabelSet {
        if left == right || right == NO_LABELS {
            left
        } else if left == NO_LABELS {
            right
        } else {
            self.union_apart(left, right)
        }
    }

    fn union_apart(&mut self, left: LabelSet, right: LabelSet) -> LabelSet {
        let key = (left.min(right), left.max(right));
        if let Some(known) = self.unions.get(&key) {
            return *known;
        }
        let union = lock(&self.plan.table).union(left, right);
        self.unions.insert(key, union);
        union
    }

    #[inline]
    fn union_of(&mut self, cells: &[LabelSet]) -> LabelSet {
        let mut union = NO_LABELS;
        for cell in cells {
            union = self.union(union, *cell);
        }
        union
    }

    fn frame(&mut self, parameters: &[LabelSet], locals: usize) -> Box<FrameLabels> {
        let mut frame = self.free.pop().unwrap_or_default();
        frame.cells.clear();
        frame.cells.extend_from_slice(parameters);
        frame.cells.resize(locals.max(parameters.len()), NO_LABELS);
        frame.locals = frame.cells.len();
        frame.pending = None;
        frame
    }

    pub fn give_back(&mut self, frame: Option<Box<FrameLabels>>) {
        if let Some(frame) = frame {
            if self.free.len() < 64 {
                self.free.push(frame);
            }
        }
    }

    /// A run of frames begins: called from outside, or by the instruction that is running.
    pub fn enter(&mut self) -> Outer {
        self.showing = None;
        self.returned = None;
        Outer {
            at: self.at,
            current: self.current,
            gathered: self.gathered,
        }
    }

    /// The labels of the first frame of a run.
    pub fn first_frame(&mut self, parameters: usize, locals: usize) -> Box<FrameLabels> {
        let labels = match self.arguments.take() {
            Some(labels) if labels.len() == parameters => labels,
            _ => {
                let (function, pc) = self.at;
                // What a fold's earlier calls returned is what this one is handed.
                let fold = self
                    .plan
                    .functions
                    .get(function)
                    .and_then(|steps| steps.get(pc))
                    .is_some_and(|step| step.transfer == Transfer::Fold);
                let mut labels = self.current;
                if fold {
                    labels = self.union(labels, self.gathered);
                }
                vec![labels; parameters]
            }
        };
        self.frame(&labels, locals)
    }

    /// The run of frames that `enter` began has ended, with a value or an error.
    pub fn leave(&mut self, outer: Outer, finished: bool) {
        self.at = outer.at;
        self.current = outer.current;
        self.gathered = outer.gathered;
        self.returned = None;
        if finished {
            self.gather(self.leaving);
        }
    }

    /// The labels of a frame called by the instruction that is running in `caller`, whose
    /// operands are still there.
    pub fn called_frame(
        &mut self,
        caller: &FrameLabels,
        parameters: usize,
        locals: usize,
    ) -> Box<FrameLabels> {
        let (function, pc) = self.at;
        match self.plan.functions[function][pc].transfer {
            Transfer::CallValue(arguments) => {
                // The function value is on top, and what it captured comes before the arguments.
                let operands = caller.top(arguments + 1);
                let mut labels = vec![
                    operands.last().copied().unwrap_or(NO_LABELS);
                    parameters.saturating_sub(arguments)
                ];
                labels.extend_from_slice(&operands[..operands.len().saturating_sub(1)]);
                self.frame(&labels, locals)
            }
            _ => self.frame(caller.top(parameters), locals),
        }
    }

    /// The call that is running in the caller has returned.
    pub fn call_returned(&mut self) {
        self.returned = Some(self.leaving);
    }

    fn apply(&mut self, function: usize, pc: usize, frame: &mut FrameLabels, taken: LabelSet) {
        let step = self.plan.functions[function][pc];
        let keep = frame
            .cells
            .len()
            .saturating_sub(step.pops as usize)
            .max(frame.locals);
        let mut result = self.union(taken, step.adds);
        if self.gathered != NO_LABELS {
            result = self.union(result, self.gathered);
        }
        match step.transfer {
            Transfer::Load(slot) => {
                let labels = frame.cells[slot];
                frame.cells.push(labels);
                return;
            }
            Transfer::Store(slot) => {
                frame.cells.truncate(keep);
                frame.cells[slot] = taken;
                return;
            }
            Transfer::UpdateLocal(slot) => {
                result = self.union(result, frame.cells[slot]);
                frame.cells[slot] = result;
            }
            Transfer::Call(_) => {
                // A call answered without a frame is one instruction, and joins like one.
                if let Some(returned) = self.returned.take() {
                    result = returned;
                }
            }
            Transfer::CallValue(_) => {
                let chosen = frame.cells.last().copied().unwrap_or(NO_LABELS);
                let returned = self.returned.take().unwrap_or(taken);
                result = self.union(chosen, returned);
            }
            _ => {}
        }
        frame.cells.truncate(keep);
        for _ in 0..step.pushes {
            frame.cells.push(result);
        }
    }

    /// The instruction at `pc` is about to run. What the one before it did is applied first, with
    /// any the interpreter ran together with it. Returns whether this one is an effect the
    /// rules must be asked about.
    #[inline]
    pub fn reach(&mut self, function: usize, pc: usize, frame: &mut FrameLabels) -> bool {
        if let Some(done) = frame.pending {
            self.apply(function, done, frame, self.current);
            self.gathered = NO_LABELS;
            if done + 1 != pc {
                self.catch_up(function, done, pc, frame);
            }
        }
        let step = &self.plan.functions[function][pc];
        let (pops, effect, transfer, text) = (step.pops, step.effect, step.transfer, step.text);
        let from = frame
            .cells
            .len()
            .saturating_sub(pops as usize)
            .max(frame.locals);
        let mut current = NO_LABELS;
        for at in from..frame.cells.len() {
            current = self.union(current, frame.cells[at]);
        }
        self.current = current;
        self.gathered = NO_LABELS;
        self.at = (function, pc);
        frame.pending = Some(pc);
        if matches!(transfer, Transfer::Return | Transfer::Try) {
            self.leaving = current;
        }
        if text == ErrorText::Sides {
            // Kept for the text of the error: whether the comparison held is not in it.
            let sides: Vec<LabelSet> = frame.top(pops as usize).iter().take(2).copied().collect();
            self.current = self.union_of(&sides);
        }
        effect
    }

    /// The interpreter runs some straight runs of instructions at once; their labels are followed
    /// one by one.
    fn catch_up(&mut self, function: usize, done: usize, pc: usize, frame: &mut FrameLabels) {
        if matches!(
            self.plan.functions[function][done].transfer,
            Transfer::Jump | Transfer::Branch
        ) {
            return;
        }
        for skipped in done + 1..pc {
            let pops = self.plan.functions[function][skipped].pops as usize;
            let operands: Vec<LabelSet> = frame.top(pops).to_vec();
            let taken = self.union_of(&operands);
            self.apply(function, skipped, frame, taken);
        }
    }

    /// The labels of what the effect about to run hands on: everything it took, and what the types
    /// of that hold.
    pub fn handed_on(&mut self) -> LabelSet {
        let held = self.plan.functions[self.at.0][self.at.1].held;
        self.union(self.current, held)
    }

    /// The labels of the operand `index` of the running instruction itself.
    pub fn operand_labels(&self, frame: &FrameLabels, index: usize) -> LabelSet {
        let pops = self.plan.functions[self.at.0][self.at.1].pops as usize;
        frame.top(pops).get(index).copied().unwrap_or(NO_LABELS)
    }

    /// The operands of the running instruction, which are still on the stack.
    pub fn operands<'a>(&self, stack: &'a [Value]) -> &'a [Value] {
        let pops = self.plan.functions[self.at.0][self.at.1].pops as usize;
        &stack[stack.len().saturating_sub(pops)..]
    }

    /// Why the rules keep data with these labels from standard error, if they do.
    fn stderr_refusal(&self, set: LabelSet) -> Option<String> {
        let labels = self.plan.labels(set);
        let decide =
            |label: Option<&str>| match self
                .plan
                .rules
                .decide(label, "output.stderr", &mut |_| true)
            {
                Verdict::Allowed => None,
                Verdict::Forbidden(rule) => Some(format!("because: {}", rule.because)),
                Verdict::NotCovered => Some("no rule permits it".to_owned()),
            };
        if labels.is_empty() {
            decide(None)
        } else {
            labels.keys().find_map(|label| decide(Some(label)))
        }
    }

    pub fn keeps_from_stderr(&self, set: LabelSet) -> bool {
        self.stderr_refusal(set).is_some()
    }

    // Errors -------------------------------------------------------------------------------

    /// An error left the instruction that is running; remember what its text may show. An error
    /// already remembered came from deeper and stays.
    pub fn error_raised(&mut self, error: &RuntimeError) {
        if self.showing.is_some() {
            return;
        }
        let (function, pc) = self.at;
        let text = self
            .plan
            .functions
            .get(function)
            .and_then(|steps| steps.get(pc))
            .map_or(ErrorText::Fixed, |step| step.text);
        if text == ErrorText::Fixed || SAYS_NOTHING.contains(&error.code.as_str()) {
            self.showing = Some(Showing {
                labels: NO_LABELS,
                reported: false,
            });
            return;
        }
        self.showing = Some(Showing {
            labels: self.handed_on(),
            reported: text != ErrorText::Unknown,
        });
    }

    /// What the error of a finished worker may show, for the instance that raises it again.
    pub fn take_showing(&mut self) -> Option<Showing> {
        self.showing.take()
    }

    pub fn raise_again(&mut self, showing: Option<Showing>) {
        self.showing = showing;
    }

    /// An error is about to become a value (a task's, an item's of `try_map_list`). A value could
    /// go anywhere, and the text would carry no labels, so a text that may show labelled data is
    /// replaced whatever the terms permit.
    pub fn error_becomes_a_value(&mut self, error: &mut RuntimeError) {
        if let Some(showing) = self.showing.take() {
            if showing.labels != NO_LABELS {
                error.message = withheld(&self.plan.labels(showing.labels), None);
            }
        }
    }

    /// An error ends the run and its text goes to standard error. Where the terms refuse that, the
    /// text is replaced and the code and position stay. Returns the message of the refusal when
    /// the flow analysis reports this text as a flow.
    pub fn error_ends_the_run(&mut self, error: &mut RuntimeError) -> Option<String> {
        let showing = self.showing.take()?;
        if showing.labels == NO_LABELS && !showing.reported {
            return None;
        }
        let refused = self.stderr_refusal(showing.labels)?;
        error.message = withheld(&self.plan.labels(showing.labels), Some(&refused));
        showing
            .reported
            .then(|| format!("{}: {}", error.code, error.message))
    }
}

/// Errors whose text is the same whatever the program's data is.
const SAYS_NOTHING: &[&str] = &[
    "R_CALL_DEPTH",
    "R_CANCELLED",
    "R_DEADLINE",
    "R_DIV_ZERO",
    "R_FLOAT_NONFINITE",
    "R_LABEL_DENIED",
    "R_MATH_DOMAIN",
    "R_NO_RETURN",
    "R_OPTION_UNWRAP",
    "R_STEP_LIMIT",
];

/// `youth_record` or `a and b`, in backticks.
fn names(labels: &BTreeMap<Arc<str>, BTreeSet<Arc<str>>>) -> String {
    labels
        .keys()
        .map(|label| format!("`{label}`"))
        .collect::<Vec<_>>()
        .join(" and ")
}

fn withheld(labels: &BTreeMap<Arc<str>, BTreeSet<Arc<str>>>, refused: Option<&str>) -> String {
    let about = if labels.is_empty() {
        "(the text of this error is withheld".to_owned()
    } else {
        format!(
            "(the text of this error is withheld: it may show data labelled {}",
            names(labels)
        )
    };
    match refused {
        Some(refused) => {
            format!("{about}; the data terms do not let that reach error output, {refused})")
        }
        None => format!("{about})"),
    }
}

/// A kind of place in words.
pub fn place_words(kind: &str) -> &'static str {
    match kind {
        "clock.read" => "the clock",
        "clock.sleep" => "a wait",
        "concurrency.parallel" => "parallel workers",
        "filesystem.read" => "the name of a file to read",
        "filesystem.write" => "a file",
        "host.call" => "a function of the host application",
        "network.http" => "the web",
        "network.socket" => "a network socket",
        "output.stderr" => "error output",
        "output.write" => "the program's output",
        "process.arguments" => "the program's arguments",
        "process.environment" => "the environment",
        "process.signals" => "signals",
        "process.spawn" => "another command",
        "process.stdin" => "the program's input",
        _ => "Python",
    }
}

/// The error that stops a run at an effect the terms refuse. `target` is `None` when the place was
/// worked out from labelled data: naming it would show some of that data.
pub fn label_denied(
    label: Option<(&str, &BTreeSet<Arc<str>>)>,
    kind: &str,
    target: Option<&str>,
    verdict: Verdict<'_>,
    artifact: &Artifact,
    span: Span,
) -> RuntimeError {
    let what = match label {
        Some((label, _)) => format!("data labelled `{label}`"),
        None => "any data".to_owned(),
    };
    let place = match target {
        Some("") => format!("{} ({kind})", place_words(kind)),
        Some(target) => format!("{} ({kind} `{target}`)", place_words(kind)),
        None => format!(
            "{} ({kind}, at a place worked out from labelled data)",
            place_words(kind)
        ),
    };
    let refused = match verdict {
        Verdict::Forbidden(rule) => {
            format!(
                "the data terms forbid {what} from reaching {place}: {}",
                rule.because
            )
        }
        _ => format!("the data terms do not permit {what} to reach {place}"),
    };
    let read = label
        .and_then(|(_, origins)| origins.first())
        .map(|origin| format!("; it was read from {origin}"))
        .unwrap_or_default();
    RuntimeError::new(
        "R_LABEL_DENIED",
        format!(
            "{refused}{read}; stopped at {} before anything was sent",
            span_text(artifact, span)
        ),
        span,
    )
}

/// The handle in an operand, or in what an instruction gave back.
pub fn handle_in(op: &Op, value: &Value, instance: u64) -> Option<HandleKey> {
    match value {
        Value::ResultOk(value) | Value::OptionSome(value) => handle_in(op, value, instance),
        // The stream an `HttpStreamOpen` gave back holds its handle last.
        Value::Record(_, fields) if matches!(op, Op::HttpStream(_)) => {
            handle_in(op, fields.last()?, instance)
        }
        Value::NativeResource(resource) => {
            let (kind, owner, id) = resource.parts();
            Some(HandleKey::Resource(kind.to_owned(), owner, id))
        }
        Value::Int(number) => {
            let number = number.to_i64()?;
            match op {
                Op::Net(_) | Op::Tls(_) => Some(HandleKey::Socket(number)),
                Op::HttpStream(_) => Some(HandleKey::HttpStream(number)),
                Op::Process(_) => Some(HandleKey::Command(instance, number)),
                _ => None,
            }
        }
        _ => None,
    }
}
