//! Artifact verifier: checks structure and types of every function before it runs.

use super::*;
use guion_model::ExternalKind;

pub fn verify(artifact: &Artifact) -> Result<(), RuntimeError> {
    if artifact.uses_int_map() {
        return verify_erased(&artifact.without_int_maps());
    }
    verify_erased(artifact)
}

fn verify_erased(artifact: &Artifact) -> Result<(), RuntimeError> {
    let fail = |msg: String| RuntimeError::new("R_ARTIFACT_INVALID", msg, Span::default());
    if !(14..=Artifact::CURRENT_VERSION).contains(&artifact.format_version) {
        return Err(RuntimeError::new(
            "R_ARTIFACT_VERSION",
            format!(
                "artifact format {} is unsupported (runtime supports 14 through {})",
                artifact.format_version,
                Artifact::CURRENT_VERSION
            ),
            Span::default(),
        ));
    }
    if artifact.functions.is_empty() {
        return Err(fail("artifact contains no functions".into()));
    }
    let mut source_names = HashSet::new();
    if artifact.sources.is_empty()
        || artifact
            .sources
            .iter()
            .any(|source| source.is_empty() || !source_names.insert(source.as_str()))
        || !artifact.sources.contains(&artifact.source_name)
    {
        return Err(fail("artifact must contain named source files".into()));
    }
    let mut record_names = HashSet::new();
    for record in &artifact.records {
        if record.name.is_empty() || !record_names.insert(record.name.clone()) {
            return Err(fail("record names must be nonempty and unique".into()));
        }
        let mut field_names = HashSet::new();
        if record.fields.is_empty()
            || record
                .fields
                .iter()
                .any(|field| field.name.is_empty() || !field_names.insert(field.name.as_str()))
        {
            return Err(fail(format!("record `{}` has invalid fields", record.name)));
        }
    }
    let reserved_types = [
        "Int",
        "Float64",
        "Bool",
        "Text",
        "Unit",
        "Json",
        "JsonError",
        "FileError",
        "TaskError",
        "Bytes",
        "List",
        "Map",
        "Option",
        "Result",
    ];
    if artifact
        .records
        .iter()
        .any(|record| reserved_types.contains(&record.name.as_str()))
    {
        return Err(fail("record name conflicts with a built-in type".into()));
    }
    if artifact.records.iter().any(|record| {
        record
            .fields
            .iter()
            .any(|field| !artifact_type_known(&field.ty, &record_names))
    }) || artifact.functions.iter().any(|function| {
        !function
            .parameters
            .iter()
            .all(|ty| artifact_type_known(ty, &record_names))
            || !artifact_type_known(&function.result, &record_names)
    }) || artifact.externals.iter().any(|external| {
        !external
            .parameters
            .iter()
            .all(|ty| artifact_type_known(ty, &record_names))
            || !artifact_type_known(&external.result, &record_names)
    }) {
        return Err(fail("artifact references an unknown type".into()));
    }
    if !artifact.functions.iter().any(|f| f.name == artifact.entry) {
        return Err(fail("entry function does not exist".into()));
    }
    let mut names = record_names
        .iter()
        .map(|name| name.as_str())
        .collect::<HashSet<_>>();
    for function in &artifact.functions {
        if function.name.is_empty() || !names.insert(function.name.as_str()) {
            return Err(fail("function names must be nonempty and unique".into()));
        }
    }
    for external in &artifact.externals {
        if external.name.is_empty()
            || external.module.is_empty()
            || external.callable.is_empty()
            || external.parameter_names.len() != external.parameters.len()
            || !names.insert(external.name.as_str())
        {
            return Err(fail(
                "external declarations must have unique names and complete signatures".into(),
            ));
        }
        let mut parameter_names = HashSet::new();
        if external
            .parameter_names
            .iter()
            .any(|name| name.is_empty() || !parameter_names.insert(name.as_str()))
        {
            return Err(fail(format!(
                "external `{}` has invalid parameter names",
                external.name
            )));
        }
        if external.kind == ExternalKind::Host {
            let part_ok = |part: &str| {
                let mut chars = part.chars();
                chars.next().is_some_and(|c| c.is_ascii_lowercase())
                    && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
            };
            if !external.module.split('.').all(part_ok) || !part_ok(&external.callable) {
                return Err(fail(format!(
                    "host function `{}` has an invalid target `{}:{}`",
                    external.name, external.module, external.callable
                )));
            }
            if external
                .parameters
                .iter()
                .chain(std::iter::once(&external.result))
                .any(|ty| !host_wire_type(ty, &artifact.records, &mut Vec::new()))
            {
                return Err(fail(format!(
                    "host function `{}` has a type that cannot cross the host boundary",
                    external.name
                )));
            }
        }
    }
    let entry = artifact
        .functions
        .iter()
        .find(|f| f.name == artifact.entry)
        .unwrap();
    if !entry.parameters.is_empty() || !matches!(entry.result, Type::Int | Type::Unit) {
        return Err(fail(
            "entry function must take no parameters and return Int or Unit".into(),
        ));
    }
    for f in &artifact.functions {
        if f.local_count < f.parameters.len() {
            return Err(fail(format!(
                "function `{}` has fewer locals than parameters",
                f.name
            )));
        }
        for i in &f.code {
            if i.span.source_id as usize >= artifact.sources.len() {
                return Err(fail(format!(
                    "function `{}` references a missing source file",
                    f.name
                )));
            }
            match i.op {
                Op::Load(s)
                | Op::Store(s)
                | Op::ListSetLocal(s)
                | Op::ArraySetLocal(s)
                | Op::ListPushLocal(s)
                | Op::CollectionLocal(_, s)
                | Op::JsonPushLocal(s)
                | Op::JsonSetLocal(s)
                    if s >= f.local_count =>
                {
                    return Err(fail(format!(
                        "function `{}` references missing local {s}",
                        f.name
                    )));
                }
                Op::Jump(t) | Op::JumpIfFalse(t) if t > f.code.len() => {
                    return Err(fail(format!(
                        "function `{}` jumps outside its code",
                        f.name
                    )));
                }
                Op::Call(target, argc)
                    if target >= artifact.functions.len()
                        || argc != artifact.functions[target].parameters.len() =>
                {
                    return Err(fail(format!(
                        "function `{}` contains an invalid call",
                        f.name
                    )));
                }
                Op::MakeClosure(target, captured)
                    if target >= artifact.functions.len()
                        || captured > artifact.functions[target].parameters.len() =>
                {
                    return Err(fail(format!(
                        "function `{}` forms a closure of a missing function",
                        f.name
                    )));
                }
                Op::MakeFn(target) if target >= artifact.functions.len() => {
                    return Err(fail(format!(
                        "function `{}` forms a value of a missing function",
                        f.name
                    )));
                }
                Op::ParallelMap(target)
                    if target >= artifact.functions.len()
                        || artifact.functions[target].parameters.len() != 1 =>
                {
                    return Err(fail(format!(
                        "function `{}` contains an invalid parallel worker",
                        f.name
                    )));
                }
                Op::SortBy(target)
                    if target >= artifact.functions.len()
                        || artifact.functions[target].parameters.len() != 2
                        || artifact.functions[target].parameters[0]
                            != artifact.functions[target].parameters[1]
                        || artifact.functions[target].result != Type::Int =>
                {
                    return Err(fail(format!(
                        "function `{}` contains an invalid sort comparator",
                        f.name
                    )));
                }
                Op::SortByKey(target)
                    if target >= artifact.functions.len()
                        || artifact.functions[target].parameters.len() != 1
                        || !is_sort_key_type(&artifact.functions[target].result) =>
                {
                    return Err(fail(format!(
                        "function `{}` contains an invalid sort key function",
                        f.name
                    )));
                }
                Op::SortByIntKey(target)
                    if target >= artifact.functions.len()
                        || artifact.functions[target].parameters.len() != 1
                        || artifact.functions[target].result != Type::Int =>
                {
                    return Err(fail(format!(
                        "function `{}` contains an invalid integer sort key function",
                        f.name
                    )));
                }
                Op::MergeSortedByIntKey(target)
                    if target >= artifact.functions.len()
                        || artifact.functions[target].parameters.len() != 1
                        || artifact.functions[target].result != Type::Int =>
                {
                    return Err(fail(format!(
                        "function `{}` contains an invalid sorted-feed key function",
                        f.name
                    )));
                }
                Op::PythonCall(target, argc)
                    if target >= artifact.externals.len()
                        || artifact.externals[target].kind != ExternalKind::Python
                        || argc != artifact.externals[target].parameters.len() =>
                {
                    return Err(fail(format!(
                        "function `{}` contains an invalid Python call",
                        f.name
                    )));
                }
                Op::HostCall(target, argc)
                    if target >= artifact.externals.len()
                        || artifact.externals[target].kind != ExternalKind::Host
                        || argc != artifact.externals[target].parameters.len() =>
                {
                    return Err(fail(format!(
                        "function `{}` contains an invalid host call",
                        f.name
                    )));
                }
                Op::PythonCallKw(target, positional_count, ref names)
                    if target >= artifact.externals.len()
                        || artifact.externals[target].kind != ExternalKind::Python
                        || positional_count > artifact.externals[target].parameters.len()
                        || positional_count + names.len()
                            > artifact.externals[target].parameters.len() =>
                {
                    return Err(fail(format!(
                        "function `{}` contains an invalid Python keyword call",
                        f.name
                    )));
                }
                Op::ReadText
                | Op::WriteText
                | Op::WriteTextAtomic
                | Op::ReadBytes
                | Op::WriteBytes
                | Op::Args
                | Op::ArgsFrom
                | Op::Assert => {}
                _ => {}
            }
        }
        verify_stack(f, artifact).map_err(|m| fail(format!("function `{}`: {m}", f.name)))?;
    }
    guion_model::validate_sort_comparator_effects(artifact).map_err(fail)?;
    Ok(())
}

fn artifact_type_known(ty: &Type, record_names: &HashSet<guion_model::RecordName>) -> bool {
    match ty {
        Type::Record(name) => record_names.contains(name.as_str()),
        Type::NativeResource(name) => matches!(
            name.as_str(),
            "FileReader"
                | "FileWriter"
                | "Db"
                | "Transaction"
                | "TomlDocument"
                | "XmlDocument"
                | "XmlReader"
                | "XmlWriter"
        ),
        Type::List(item) | Type::Map(item) | Type::IntMap(item) | Type::Option(item) => {
            artifact_type_known(item, record_names)
        }
        Type::Result(ok, err) => {
            artifact_type_known(ok, record_names) && artifact_type_known(err, record_names)
        }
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
        | Type::Array(_)
        | Type::Unit => true,
        Type::Channel(item) => artifact_type_known(item, record_names),
        Type::RecordApp(_, _) | Type::Task(_) => false,
        Type::Fn(parameters, result) => {
            parameters
                .iter()
                .all(|parameter| artifact_type_known(parameter, record_names))
                && artifact_type_known(result, record_names)
        }
    }
}

fn type_contains_native_resource(ty: &Type) -> bool {
    match ty {
        Type::NativeResource(_) => true,
        Type::List(item) | Type::Map(item) | Type::IntMap(item) | Type::Option(item) => {
            type_contains_native_resource(item)
        }
        Type::Result(ok, err) => {
            type_contains_native_resource(ok) || type_contains_native_resource(err)
        }
        _ => false,
    }
}

#[derive(Clone)]
pub struct FlowState {
    pub stack: SharedStack<Type>,
    pub locals: SharedSlots<Option<Type>>,
}

/// The instructions still to be looked at.
struct Pending {
    order: Order,
    arrived: VecDeque<usize>,
    earliest: std::collections::BinaryHeap<std::cmp::Reverse<usize>>,
    /// Which are in `earliest`, so that each is there once.
    queued: Vec<bool>,
}

impl Pending {
    fn new(order: Order, len: usize) -> Self {
        Self {
            order,
            arrived: VecDeque::new(),
            earliest: std::collections::BinaryHeap::new(),
            queued: vec![false; len],
        }
    }

    fn push(&mut self, pc: usize) {
        match self.order {
            Order::Arrival => self.arrived.push_back(pc),
            Order::Program => {
                if !std::mem::replace(&mut self.queued[pc], true) {
                    self.earliest.push(std::cmp::Reverse(pc));
                }
            }
        }
    }

    fn pop(&mut self) -> Option<usize> {
        match self.order {
            Order::Arrival => self.arrived.pop_front(),
            Order::Program => {
                let std::cmp::Reverse(pc) = self.earliest.pop()?;
                self.queued[pc] = false;
                Some(pc)
            }
        }
    }
}

/// Where two paths meet, a local they give different types holds none.
fn forget_on_difference(old: &Option<Type>, new: &Option<Type>) -> Option<Option<Type>> {
    (old != new && old.is_some()).then_some(None)
}

thread_local! {
    /// Values popped by the instruction being verified, whether one was a function and whether
    /// one was a `Result`: how [`stack_shapes`] learns each instruction's stack effect from the
    /// checks below.
    static POPPED: std::cell::Cell<(usize, bool, bool)> =
        const { std::cell::Cell::new((0, false, false)) };
}

fn pop_type(stack: &mut SharedStack<Type>, pc: usize) -> Result<Type, String> {
    let ty = stack
        .pop()
        .ok_or_else(|| format!("stack underflow at instruction {pc}"))?;
    POPPED.with(|popped| {
        let (count, function, result) = popped.get();
        popped.set((
            count + 1,
            function || matches!(ty, Type::Fn(..)),
            result || matches!(ty, Type::Result(..)),
        ));
    });
    Ok(ty)
}

/// What one instruction does to the operand stack, as the verifier simulates it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StackShape {
    pub pops: usize,
    pub pushes: usize,
    /// One of the popped values is a function value.
    pub pops_function: bool,
    /// One of the popped values is a `Result`.
    pub pops_result: bool,
    /// The types of the popped values, the first pushed first.
    pub operands: Vec<Type>,
    /// The types of the pushed values, the first pushed first.
    pub results: Vec<Type>,
}

/// The stack effect of every reachable instruction of every function (`None` for an instruction
/// the verifier never reaches), from the same simulation that verifies the artifact.
pub fn stack_shapes(artifact: &Artifact) -> Result<Vec<Vec<Option<StackShape>>>, RuntimeError> {
    let erased;
    let artifact = if artifact.uses_int_map() {
        erased = artifact.without_int_maps();
        &erased
    } else {
        artifact
    };
    verify_erased(artifact)?;
    artifact
        .functions
        .iter()
        .map(|function| {
            let mut shapes = vec![None; function.code.len()];
            verify_stack_recording(function, artifact, Some(&mut shapes)).map_err(|message| {
                RuntimeError::new(
                    "R_ARTIFACT_INVALID",
                    format!("function `{}`: {message}", function.name),
                    Span::default(),
                )
            })?;
            Ok(shapes)
        })
        .collect()
}

fn value_type(value: &Value) -> Option<Type> {
    Some(match value {
        Value::Int(_) => Type::Int,
        Value::Float64(_) => Type::Float64,
        Value::Record(name, _) => Type::Record(name.to_string()),
        Value::NativeResource(resource) => Type::NativeResource(resource.kind().to_owned()),
        Value::Bool(_) => Type::Bool,
        Value::Text(_) => Type::Text,
        Value::Bytes(_) => Type::Bytes,
        Value::Array(array) => Type::Array(array.element()),
        Value::Unit => Type::Unit,
        Value::Task(_) | Value::Channel(_) => return None,
        Value::List(items) => {
            let first = items.first()?;
            let item_type = value_type(first)?;
            if items
                .iter()
                .skip(1)
                .any(|item| value_type(item).as_ref() != Some(&item_type))
            {
                return None;
            }
            Type::List(Box::new(item_type))
        }
        Value::Float64List(_) => Type::List(Box::new(Type::Float64)),
        Value::Map(items) => {
            let first = items.iter_unordered().next()?.1;
            let item_type = value_type(first)?;
            if items
                .iter_unordered()
                .any(|(_, item)| value_type(item).as_ref() != Some(&item_type))
            {
                return None;
            }
            Type::Map(Box::new(item_type))
        }
        Value::OptionNone => return None,
        Value::OptionSome(value) => Type::Option(Box::new(value_type(value)?)),
        Value::ResultOk(value) => {
            Type::Result(Box::new(value_type(value)?), Box::new(Type::TaskError))
        }
        Value::ResultErr(value) => Type::Result(Box::new(Type::Unit), Box::new(value_type(value)?)),
        Value::TaskError(_) => Type::TaskError,
        Value::Json(_) => Type::Json,
        Value::JsonError(_) => Type::JsonError,
        Value::FileError(_) => Type::FileError,
        Value::HttpError(_) => Type::HttpError,
        // A function value is never a constant; the verifier only learns its type from the
        // function table (`MakeFn`).
        Value::Function(_) | Value::Closure(..) => return None,
    })
}

/// Checks what a collection function takes besides the collection itself. The type it gives
/// back is that of an item moved out of the collection, which `TakeItem` leaves on the stack.
fn verify_collection_arguments(
    function: &guion_model::CollectionFunction,
    collection: &Type,
    records: &[guion_model::RecordDefinition],
    stack: &mut SharedStack<Type>,
    pc: usize,
) -> Result<Option<Type>, String> {
    use guion_model::CollectionFunction as C;
    let wrong = || {
        format!(
            "{} operands have the wrong type at instruction {pc}",
            function.builtin_name()
        )
    };
    match (function, collection) {
        (C::ListInsert, Type::List(item)) => {
            if pop_type(stack, pc)? != **item || pop_type(stack, pc)? != Type::Int {
                return Err(wrong());
            }
        }
        (C::ListRemove, Type::List(_)) => {
            if pop_type(stack, pc)? != Type::Int {
                return Err(wrong());
            }
        }
        (C::MapRemove, Type::Map(_)) => {
            if pop_type(stack, pc)? != Type::Text {
                return Err(wrong());
            }
        }
        (C::MapValues | C::IntMapKeys | C::IntMapValues, Type::Map(_)) => {}
        (C::TakeItem, Type::List(item)) => {
            if pop_type(stack, pc)? != Type::Int {
                return Err(wrong());
            }
            return Ok(Some((**item).clone()));
        }
        (C::TakeItem, Type::Map(item)) => {
            if pop_type(stack, pc)? != Type::Text {
                return Err(wrong());
            }
            return Ok(Some((**item).clone()));
        }
        (C::SetFromList, Type::List(item)) if matches!(**item, Type::Int | Type::Text) => {}
        (C::SetAdd | C::SetRemove, Type::Record(name)) if is_set(records, name) => {
            if !matches!(pop_type(stack, pc)?, Type::Int | Type::Text) {
                return Err(wrong());
            }
        }
        (C::SetUnion | C::SetIntersection | C::SetDifference, Type::Record(name))
            if is_set(records, name) =>
        {
            if pop_type(stack, pc)? != *collection {
                return Err(wrong());
            }
        }
        _ => return Err(wrong()),
    }
    Ok(None)
}

/// Whether the record `name` is laid out as a set: one field, a map to `Bool`.
fn is_set(records: &[guion_model::RecordDefinition], name: &str) -> bool {
    records.iter().any(|record| {
        &*record.name == name
            && matches!(
                record.fields.as_slice(),
                [field] if matches!(
                    &field.ty,
                    Type::Map(value) | Type::IntMap(value) if **value == Type::Bool
                )
            )
    })
}

/// Pops the operands of `Op::Collection` and gives the collection's type.
fn verify_collection_operands(
    function: &guion_model::CollectionFunction,
    records: &[guion_model::RecordDefinition],
    stack: &mut SharedStack<Type>,
    pc: usize,
) -> Result<Type, String> {
    let at = stack
        .len()
        .checked_sub(function.arity())
        .ok_or_else(|| format!("stack underflow at instruction {pc}"))?;
    let collection = stack
        .get(at)
        .cloned()
        .ok_or_else(|| format!("stack underflow at instruction {pc}"))?;
    verify_collection_arguments(function, &collection, records, stack, pc)?;
    pop_type(stack, pc)?;
    Ok(collection)
}

fn collection_result(
    function: &guion_model::CollectionFunction,
    collection: Type,
    pc: usize,
) -> Result<Type, String> {
    use guion_model::CollectionFunction as C;
    Ok(match (function, collection) {
        (
            C::ListInsert
            | C::ListRemove
            | C::MapRemove
            | C::SetAdd
            | C::SetRemove
            | C::SetUnion
            | C::SetIntersection
            | C::SetDifference,
            collection,
        ) => collection,
        (C::SetFromList, _) => Type::Map(Box::new(Type::Bool)),
        (C::MapValues | C::IntMapValues, Type::Map(item)) => Type::List(item),
        (C::IntMapKeys, Type::Map(_)) => Type::List(Box::new(Type::Int)),
        _ => {
            return Err(format!(
                "{} requires a Map at instruction {pc}",
                function.builtin_name()
            ))
        }
    })
}

/// For each local of `function`, whether every `Load` of it copies a value whose copy is
/// charged nothing whatever the value is: a number, a `Bool`, `Unit`, or a text, list, map or
/// JSON value, which share their storage. The type is the one this verifier gives the `Load`,
/// so a local that holds a record at one `Load` and an `Int` at another is not one of them.
/// Every local is charged in a function this cannot type. The artifact is one without
/// `Map[Int, T]`, which the verifier reads in an erased form.
pub(crate) fn locals_copied_without_charge(
    function: &guion_model::Function,
    artifact: &Artifact,
) -> Vec<bool> {
    let mut free = vec![false; function.local_count];
    let mut shapes = vec![None; function.code.len()];
    if verify_stack_recording(function, artifact, Some(&mut shapes)).is_err() {
        return free;
    }
    let mut charged = vec![false; function.local_count];
    for (instruction, shape) in function.code.iter().zip(&shapes) {
        let Op::Load(slot) = instruction.op else {
            continue;
        };
        let (Some(free), Some(charged)) = (free.get_mut(slot), charged.get_mut(slot)) else {
            continue;
        };
        let loaded = shape.as_ref().and_then(|shape| shape.results.first());
        match loaded {
            Some(
                Type::Int
                | Type::Float64
                | Type::Bool
                | Type::Unit
                | Type::Text
                | Type::Json
                | Type::List(_)
                | Type::Map(_),
            ) => *free = true,
            // Another type, or a `Load` the verifier never reached.
            _ => *charged = true,
        }
    }
    for (free, charged) in free.iter_mut().zip(charged) {
        *free &= !charged;
    }
    free
}

fn verify_stack(function: &guion_model::Function, artifact: &Artifact) -> Result<(), String> {
    verify_stack_recording(function, artifact, None)
}

/// Which instruction with a new or changed state is looked at next.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Order {
    /// The earliest in the function: code is looked at once every way into it from above is
    /// known, so a function without loops is walked once.
    Program,
    /// The one that has waited longest, which decides which of an invalid function's faults is
    /// the one reported.
    Arrival,
}

fn verify_stack_recording(
    function: &guion_model::Function,
    artifact: &Artifact,
    mut shapes: Option<&mut Vec<Option<StackShape>>>,
) -> Result<(), String> {
    // Both orders accept the same functions. Arrival order can walk the rest of a function again
    // for every branch in it, so it is only used to name the fault of a function already refused.
    verify_stack_in_order(function, artifact, shapes.as_deref_mut(), Order::Program)
        .or_else(|_| verify_stack_in_order(function, artifact, shapes, Order::Arrival))
}

fn verify_stack_in_order(
    function: &guion_model::Function,
    artifact: &Artifact,
    mut shapes: Option<&mut Vec<Option<StackShape>>>,
    order: Order,
) -> Result<(), String> {
    if function.code.is_empty() {
        return Err("function has no instructions".into());
    }
    // One state is kept for every instruction, so they share what they have in common.
    let mut initial = FlowState {
        stack: SharedStack::new(),
        locals: SharedSlots::new(function.local_count, None),
    };
    for (slot, ty) in function.parameters.iter().enumerate() {
        initial
            .locals
            .set(slot, Some(ty.clone()))
            .ok_or("function has fewer locals than parameters")?;
    }
    let mut states = vec![None; function.code.len()];
    let mut pending = Pending::new(order, function.code.len());
    states[0] = Some(initial);
    pending.push(0);
    let mut has_return = false;
    while let Some(pc) = pending.pop() {
        let instruction = &function.code[pc];
        let mut state = states[pc].clone().unwrap();
        let mut successors = Vec::new();
        let height = state.stack.len();
        POPPED.with(|popped| popped.set((0, false, false)));
        match &instruction.op {
            Op::Const(value) => {
                let ty = value_type(value).ok_or_else(|| {
                    format!("invalid or heterogeneous constant at instruction {pc}")
                })?;
                if !value_matches(value, &ty, &artifact.records) {
                    return Err(format!(
                        "constant violates its record schema at instruction {pc}"
                    ));
                }
                state.stack.push(ty);
            }
            Op::Constant(constant) => {
                if !value_matches(&constant.value, &constant.ty, &artifact.records) {
                    return Err(format!(
                        "constant does not match its type at instruction {pc}"
                    ));
                }
                state.stack.push(constant.ty.clone());
            }
            Op::Load(slot) => state.stack.push(
                state
                    .locals
                    .get(*slot)
                    .and_then(Clone::clone)
                    .ok_or_else(|| format!("read of uninitialized local at instruction {pc}"))?,
            ),
            Op::Store(slot) => {
                let ty = pop_type(&mut state.stack, pc)?;
                state
                    .locals
                    .set(*slot, Some(ty))
                    .ok_or_else(|| format!("local out of range at instruction {pc}"))?;
            }
            Op::ListPushLocal(slot) => {
                let value = pop_type(&mut state.stack, pc)?;
                let Type::List(item) = state
                    .locals
                    .get(*slot)
                    .and_then(Option::as_ref)
                    .ok_or_else(|| format!("list_push reads an uninitialized local at {pc}"))?
                else {
                    return Err(format!("list_push local is not a List at instruction {pc}"));
                };
                if item.as_ref() != &value {
                    return Err(format!("list_push item type mismatch at instruction {pc}"));
                }
            }
            Op::JsonPushLocal(slot) => {
                if pop_type(&mut state.stack, pc)? != Type::Json {
                    return Err(format!("json_push value must be Json at instruction {pc}"));
                }
                if state.locals.get(*slot).and_then(Option::as_ref) != Some(&Type::Json) {
                    return Err(format!("json_push local is not Json at instruction {pc}"));
                }
            }
            Op::JsonSetLocal(slot) => {
                if pop_type(&mut state.stack, pc)? != Type::Json {
                    return Err(format!("json_set value must be Json at instruction {pc}"));
                }
                if pop_type(&mut state.stack, pc)? != Type::Text {
                    return Err(format!("json_set key must be Text at instruction {pc}"));
                }
                if state.locals.get(*slot).and_then(Option::as_ref) != Some(&Type::Json) {
                    return Err(format!("json_set local is not Json at instruction {pc}"));
                }
            }
            Op::ListSetLocal(slot) => {
                let value = pop_type(&mut state.stack, pc)?;
                if pop_type(&mut state.stack, pc)? != Type::Int {
                    return Err(format!("list_set index requires Int at instruction {pc}"));
                }
                let Type::List(item) = state
                    .locals
                    .get(*slot)
                    .and_then(Option::as_ref)
                    .ok_or_else(|| format!("list_set reads an uninitialized local at {pc}"))?
                else {
                    return Err(format!("list_set local is not a List at instruction {pc}"));
                };
                if item.as_ref() != &value {
                    return Err(format!("list_set item type mismatch at instruction {pc}"));
                }
            }
            Op::ArraySetLocal(slot) => {
                let value = pop_type(&mut state.stack, pc)?;
                if pop_type(&mut state.stack, pc)? != Type::Int {
                    return Err(format!("array_set index requires Int at instruction {pc}"));
                }
                let Some(Type::Array(element)) = state.locals.get(*slot).and_then(Option::as_ref)
                else {
                    return Err(format!(
                        "array_set local is not an array at instruction {pc}"
                    ));
                };
                if element.scalar_type() != value {
                    return Err(format!("array_set value type mismatch at instruction {pc}"));
                }
            }
            Op::Pop | Op::Print | Op::PrintErr => {
                pop_type(&mut state.stack, pc)?;
            }
            Op::Show(function) => {
                use guion_model::ShowFunction as S;
                let operands: &[Type] = match function {
                    S::ToText => {
                        pop_type(&mut state.stack, pc)?;
                        &[]
                    }
                    S::FormatFloat => &[Type::Float64, Type::Int],
                    S::TextRepeat | S::TextPadLeft | S::TextPadRight => &[Type::Text, Type::Int],
                };
                for expected in operands.iter().rev() {
                    if pop_type(&mut state.stack, pc)? != *expected {
                        return Err(format!(
                            "{} has an operand of the wrong type at instruction {pc}",
                            function.op_name()
                        ));
                    }
                }
                state.stack.push(Type::Text);
            }
            Op::Format(spec) => {
                use guion_model::FormatOperand;
                let operand = match pop_type(&mut state.stack, pc)? {
                    Type::Int => FormatOperand::Int,
                    Type::Float64 => FormatOperand::Float64,
                    Type::Text => FormatOperand::Text,
                    _ => FormatOperand::Other,
                };
                guion_model::FormatSpec::parse(spec)
                    .and_then(|spec| spec.check(operand))
                    .map_err(|message| format!("bad format at instruction {pc}: {message}"))?;
                state.stack.push(Type::Text);
            }
            Op::AssertFail { operands, message } => {
                if *message && pop_type(&mut state.stack, pc)? != Type::Text {
                    return Err(format!("assert message must be Text at instruction {pc}"));
                }
                if *operands && pop_type(&mut state.stack, pc)? != pop_type(&mut state.stack, pc)? {
                    return Err(format!(
                        "assert operands differ in type at instruction {pc}"
                    ));
                }
            }
            Op::AssertValues => {
                if pop_type(&mut state.stack, pc)? != Type::Bool {
                    return Err(format!("assert requires Bool at instruction {pc}"));
                }
                if pop_type(&mut state.stack, pc)? != pop_type(&mut state.stack, pc)? {
                    return Err(format!(
                        "assert operands differ in type at instruction {pc}"
                    ));
                }
            }
            Op::Assert => {
                if pop_type(&mut state.stack, pc)? != Type::Bool {
                    return Err(format!("assert requires Bool at instruction {pc}"));
                }
                state.stack.push(Type::Unit);
            }
            Op::IsOk | Op::GetError => {
                let Type::Result(ok, err) = pop_type(&mut state.stack, pc)? else {
                    return Err(format!(
                        "result operation requires Result at instruction {pc}"
                    ));
                };
                if matches!(instruction.op, Op::IsOk) {
                    state.stack.push(Type::Bool);
                } else {
                    state.stack.push(*err);
                }
                let _ = ok;
            }
            Op::IsSome => {
                if !matches!(pop_type(&mut state.stack, pc)?, Type::Option(_)) {
                    return Err(format!("is_some requires Option at instruction {pc}"));
                }
                state.stack.push(Type::Bool);
            }
            Op::Unwrap => match pop_type(&mut state.stack, pc)? {
                Type::Result(ok, _) | Type::Option(ok) => state.stack.push(*ok),
                _ => {
                    return Err(format!(
                        "unwrap requires Result or Option at instruction {pc}"
                    ));
                }
            },
            Op::MakeOk | Op::MakeErr => {
                let Type::Result(ok, err) = &function.result else {
                    return Err(format!(
                        "Result constructor outside Result-returning function at instruction {pc}"
                    ));
                };
                let expected = if matches!(instruction.op, Op::MakeOk) {
                    ok.as_ref()
                } else {
                    err.as_ref()
                };
                if pop_type(&mut state.stack, pc)? != *expected {
                    return Err(format!(
                        "Result constructor payload type mismatch at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Result(ok.clone(), err.clone()));
            }
            Op::MakeNone | Op::MakeSome => {
                let Type::Option(item) = &function.result else {
                    return Err(format!(
                        "Option constructor outside Option-returning function at instruction {pc}"
                    ));
                };
                if matches!(instruction.op, Op::MakeSome)
                    && pop_type(&mut state.stack, pc)? != **item
                {
                    return Err(format!(
                        "Option constructor payload mismatch at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Option(item.clone()));
            }
            Op::TryResult => {
                let Type::Result(ok, err) = pop_type(&mut state.stack, pc)? else {
                    return Err(format!("`?` requires Result at instruction {pc}"));
                };
                let Type::Result(_, function_error) = &function.result else {
                    return Err(format!(
                        "`?` outside Result-returning function at instruction {pc}"
                    ));
                };
                if err.as_ref() != function_error.as_ref() {
                    return Err(format!("`?` error type mismatch at instruction {pc}"));
                }
                state.stack.push(*ok);
            }
            Op::TaskIndex | Op::TaskCode | Op::TaskMessage => {
                if pop_type(&mut state.stack, pc)? != Type::TaskError {
                    return Err(format!(
                        "task error accessor requires TaskError at instruction {pc}"
                    ));
                }
                state.stack.push(if instruction.op == Op::TaskIndex {
                    Type::Int
                } else {
                    Type::Text
                });
            }
            Op::JsonNull | Op::JsonArray | Op::JsonObject => {
                state.stack.push(Type::Json);
            }
            Op::JsonBool => {
                if pop_type(&mut state.stack, pc)? != Type::Bool {
                    return Err(format!("json_bool requires Bool at instruction {pc}"));
                }
                state.stack.push(Type::Json);
            }
            Op::JsonInt => {
                if pop_type(&mut state.stack, pc)? != Type::Int {
                    return Err(format!("json_int requires Int at instruction {pc}"));
                }
                state.stack.push(Type::Json);
            }
            Op::JsonFloat => {
                if pop_type(&mut state.stack, pc)? != Type::Float64 {
                    return Err(format!("json_float requires Float64 at instruction {pc}"));
                }
                state.stack.push(Type::Json);
            }
            Op::JsonText => {
                if pop_type(&mut state.stack, pc)? != Type::Text {
                    return Err(format!("json_text requires Text at instruction {pc}"));
                }
                state.stack.push(Type::Json);
            }
            Op::JsonPush => {
                if pop_type(&mut state.stack, pc)? != Type::Json
                    || pop_type(&mut state.stack, pc)? != Type::Json
                {
                    return Err(format!(
                        "json_push requires Json and Json at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Json);
            }
            Op::JsonSet => {
                if pop_type(&mut state.stack, pc)? != Type::Json
                    || pop_type(&mut state.stack, pc)? != Type::Text
                    || pop_type(&mut state.stack, pc)? != Type::Json
                {
                    return Err(format!(
                        "json_set requires Json, Text and Json at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Json);
            }
            Op::JsonParse => {
                if pop_type(&mut state.stack, pc)? != Type::Text {
                    return Err(format!("json_parse requires Text at instruction {pc}"));
                }
                state.stack.push(Type::Result(
                    Box::new(Type::Json),
                    Box::new(Type::JsonError),
                ));
            }
            Op::JsonStringify => {
                if pop_type(&mut state.stack, pc)? != Type::Json {
                    return Err(format!("json_stringify requires Json at instruction {pc}"));
                }
                state.stack.push(Type::Text);
            }
            Op::JsonStringifyPairs => {
                if pop_type(&mut state.stack, pc)? != Type::Text
                    || pop_type(&mut state.stack, pc)? != Type::Text
                    || pop_type(&mut state.stack, pc)?
                        != Type::Map(Box::new(Type::List(Box::new(Type::Text))))
                {
                    return Err(format!(
                        "json_stringify_pairs requires Map[Text, List[Text]], Text and Text at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Text);
            }
            Op::JsonGet | Op::JsonHas => {
                if pop_type(&mut state.stack, pc)? != Type::Text
                    || pop_type(&mut state.stack, pc)? != Type::Json
                {
                    return Err(format!(
                        "JSON key operation requires Json and Text at instruction {pc}"
                    ));
                }
                state.stack.push(if matches!(instruction.op, Op::JsonHas) {
                    Type::Bool
                } else {
                    Type::Json
                });
            }
            Op::JsonIndex => {
                if pop_type(&mut state.stack, pc)? != Type::Int
                    || pop_type(&mut state.stack, pc)? != Type::Json
                {
                    return Err(format!(
                        "json_index requires Json and Int at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Json);
            }
            Op::JsonLength => {
                if pop_type(&mut state.stack, pc)? != Type::Json {
                    return Err(format!("json_len requires Json at instruction {pc}"));
                }
                state.stack.push(Type::Int);
            }
            Op::JsonIntColumn | Op::JsonTextCategories => {
                if pop_type(&mut state.stack, pc)? != Type::Text
                    || pop_type(&mut state.stack, pc)? != Type::Json
                {
                    return Err(format!(
                        "JSON column operation requires Json and Text at instruction {pc}"
                    ));
                }
                state
                    .stack
                    .push(if matches!(instruction.op, Op::JsonIntColumn) {
                        Type::List(Box::new(Type::Int))
                    } else {
                        Type::Json
                    });
            }
            Op::JsonAsIntList => {
                if pop_type(&mut state.stack, pc)? != Type::Json {
                    return Err(format!(
                        "json_as_int_list requires Json at instruction {pc}"
                    ));
                }
                state.stack.push(Type::List(Box::new(Type::Int)));
            }
            Op::JsonProjectColumns => {
                let text_list = Type::List(Box::new(Type::Text));
                if pop_type(&mut state.stack, pc)? != text_list
                    || pop_type(&mut state.stack, pc)? != Type::List(Box::new(Type::Text))
                    || pop_type(&mut state.stack, pc)? != Type::Text
                {
                    return Err(format!(
                        "json_project_columns requires Text, List[Text], and List[Text] at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Result(
                    Box::new(Type::Json),
                    Box::new(Type::JsonError),
                ));
            }
            Op::JsonTextCategoriesValues => {
                if pop_type(&mut state.stack, pc)? != Type::Json {
                    return Err(format!(
                        "json_text_categories_values requires Json at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Json);
            }
            Op::JsonTryGet | Op::JsonTryIndex => {
                let expected = if instruction.op == Op::JsonTryGet {
                    Type::Text
                } else {
                    Type::Int
                };
                if pop_type(&mut state.stack, pc)? != expected
                    || pop_type(&mut state.stack, pc)? != Type::Json
                {
                    return Err(format!(
                        "JSON accessor argument types do not match at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Result(
                    Box::new(Type::Json),
                    Box::new(Type::JsonError),
                ));
            }
            Op::JsonTryGetText | Op::JsonTryGetInt => {
                if pop_type(&mut state.stack, pc)? != Type::Text
                    || pop_type(&mut state.stack, pc)? != Type::Json
                {
                    return Err(format!(
                        "JSON accessor argument types do not match at instruction {pc}"
                    ));
                }
                let result = if instruction.op == Op::JsonTryGetText {
                    Type::Text
                } else {
                    Type::Int
                };
                state
                    .stack
                    .push(Type::Result(Box::new(result), Box::new(Type::JsonError)));
            }
            Op::JsonTryText | Op::JsonTryInt | Op::JsonTryBool | Op::JsonTryFloat => {
                if pop_type(&mut state.stack, pc)? != Type::Json {
                    return Err(format!("JSON conversion requires Json at instruction {pc}"));
                }
                let result = match instruction.op {
                    Op::JsonTryText => Type::Text,
                    Op::JsonTryInt => Type::Int,
                    Op::JsonTryBool => Type::Bool,
                    Op::JsonTryFloat => Type::Float64,
                    _ => unreachable!(),
                };
                state
                    .stack
                    .push(Type::Result(Box::new(result), Box::new(Type::JsonError)));
            }
            Op::JsonAsText | Op::JsonAsInt | Op::JsonAsFloat | Op::JsonAsBool | Op::JsonIsNull => {
                if pop_type(&mut state.stack, pc)? != Type::Json {
                    return Err(format!("JSON conversion requires Json at instruction {pc}"));
                }
                state.stack.push(match instruction.op {
                    Op::JsonAsText => Type::Text,
                    Op::JsonAsInt => Type::Int,
                    Op::JsonAsFloat => Type::Float64,
                    Op::JsonAsBool | Op::JsonIsNull => Type::Bool,
                    _ => unreachable!(),
                });
            }
            Op::JsonErrorMessage | Op::JsonErrorColumn | Op::JsonErrorLine | Op::JsonErrorCode => {
                if pop_type(&mut state.stack, pc)? != Type::JsonError {
                    return Err(format!(
                        "JSON error accessor requires JsonError at instruction {pc}"
                    ));
                }
                state.stack.push(match instruction.op {
                    Op::JsonErrorColumn | Op::JsonErrorLine => Type::Int,
                    _ => Type::Text,
                });
            }
            Op::FileErrorCode | Op::FileErrorMessage | Op::FileErrorLine | Op::FileErrorColumn => {
                if pop_type(&mut state.stack, pc)? != Type::FileError {
                    return Err(format!(
                        "file error accessor requires FileError at instruction {pc}"
                    ));
                }
                state.stack.push(
                    if matches!(instruction.op, Op::FileErrorLine | Op::FileErrorColumn) {
                        Type::Int
                    } else {
                        Type::Text
                    },
                );
            }
            Op::HttpErrorCode | Op::HttpErrorMessage => {
                if pop_type(&mut state.stack, pc)? != Type::HttpError {
                    return Err(format!(
                        "HTTP error accessor requires HttpError at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Text);
            }
            Op::Add => {
                let right = pop_type(&mut state.stack, pc)?;
                let left = pop_type(&mut state.stack, pc)?;
                if left != right || !matches!(left, Type::Int | Type::Text | Type::Float64) {
                    return Err(format!("invalid operands to add at instruction {pc}"));
                }
                state.stack.push(left);
            }
            Op::Subtract | Op::Multiply => {
                let right = pop_type(&mut state.stack, pc)?;
                let left = pop_type(&mut state.stack, pc)?;
                if left != right || !matches!(left, Type::Int | Type::Float64) {
                    return Err(format!(
                        "arithmetic requires matching numeric types at instruction {pc}"
                    ));
                }
                state.stack.push(left);
            }
            Op::Divide => {
                if pop_type(&mut state.stack, pc)? != Type::Float64
                    || pop_type(&mut state.stack, pc)? != Type::Float64
                {
                    return Err(format!(
                        "Float64 division requires Float64 at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Float64);
            }
            Op::FloatSqrt => {
                if pop_type(&mut state.stack, pc)? != Type::Float64 {
                    return Err(format!("sqrt requires Float64 at instruction {pc}"));
                }
                state.stack.push(Type::Float64);
            }
            Op::Array(function, element) => {
                if !function.element_class().accepts(*element) {
                    return Err(format!(
                        "{} does not accept {} arrays at instruction {pc}",
                        function.op_name(),
                        element.name()
                    ));
                }
                let (operands, result) = function.signature(*element);
                for operand in operands.iter().rev() {
                    let actual = pop_type(&mut state.stack, pc)?;
                    let matches = match operand {
                        guion_model::ArrayOperand::Exact(expected) => actual == *expected,
                        guion_model::ArrayOperand::AnyArray => matches!(actual, Type::Array(_)),
                    };
                    if !matches {
                        return Err(format!(
                            "{} expects {operand:?}, found {actual:?} at instruction {pc}",
                            function.op_name()
                        ));
                    }
                }
                state.stack.push(result);
            }
            Op::Collection(function) => {
                let collection =
                    verify_collection_operands(function, &artifact.records, &mut state.stack, pc)?;
                state
                    .stack
                    .push(collection_result(function, collection, pc)?);
            }
            Op::CollectionLocal(function, slot) => {
                let collection = state
                    .locals
                    .get(*slot)
                    .and_then(Option::as_ref)
                    .cloned()
                    .ok_or_else(|| {
                        format!(
                            "{} updates an uninitialized local at {pc}",
                            function.builtin_name()
                        )
                    })?;
                if !function.updates_local() {
                    return Err(format!(
                        "{} cannot update a local at {pc}",
                        function.builtin_name()
                    ));
                }
                if let Some(taken) = verify_collection_arguments(
                    function,
                    &collection,
                    &artifact.records,
                    &mut state.stack,
                    pc,
                )? {
                    state.stack.push(taken);
                }
            }
            Op::List(function) => {
                use guion_model::ListFunction as L;
                let name = function.builtin_name();
                let list_item = |ty: Type| match ty {
                    Type::List(item) => Ok(*item),
                    _ => Err(format!("{name} requires a List at instruction {pc}")),
                };
                let result = match function {
                    L::Slice => {
                        if pop_type(&mut state.stack, pc)? != Type::Int
                            || pop_type(&mut state.stack, pc)? != Type::Int
                        {
                            return Err(format!("{name} bounds must be Int at instruction {pc}"));
                        }
                        Type::List(Box::new(list_item(pop_type(&mut state.stack, pc)?)?))
                    }
                    L::Concat => {
                        let right = pop_type(&mut state.stack, pc)?;
                        let left = pop_type(&mut state.stack, pc)?;
                        list_item(left.clone())?;
                        if left != right {
                            return Err(format!(
                                "{name} requires two lists of the same type at instruction {pc}"
                            ));
                        }
                        left
                    }
                    L::Reverse => Type::List(Box::new(list_item(pop_type(&mut state.stack, pc)?)?)),
                    L::Contains | L::IndexOf | L::Count => {
                        let value = pop_type(&mut state.stack, pc)?;
                        let item = list_item(pop_type(&mut state.stack, pc)?)?;
                        if item != value {
                            return Err(format!(
                                "{name} value type differs from list item at instruction {pc}"
                            ));
                        }
                        match function {
                            L::Contains => Type::Bool,
                            L::IndexOf => Type::Option(Box::new(Type::Int)),
                            _ => Type::Int,
                        }
                    }
                    L::Range | L::RangeStep => {
                        for _ in 0..function.arity() {
                            if pop_type(&mut state.stack, pc)? != Type::Int {
                                return Err(format!(
                                    "{name} operands must be Int at instruction {pc}"
                                ));
                            }
                        }
                        Type::List(Box::new(Type::Int))
                    }
                    L::Sum | L::SumFloat | L::Min | L::Max => {
                        let item = list_item(pop_type(&mut state.stack, pc)?)?;
                        let wanted = match function {
                            L::Sum => matches!(item, Type::Int),
                            L::SumFloat => matches!(item, Type::Float64),
                            _ => matches!(item, Type::Int | Type::Float64),
                        };
                        if !wanted {
                            return Err(format!(
                                "{name} requires a List of Int or Float64 at instruction {pc}"
                            ));
                        }
                        if matches!(function, L::Sum | L::SumFloat) {
                            item
                        } else {
                            Type::Option(Box::new(item))
                        }
                    }
                    L::Argsort => {
                        let item = list_item(pop_type(&mut state.stack, pc)?)?;
                        if !is_sort_key_type(&item) {
                            return Err(format!(
                                "{name} requires a List of Text, Int or Float64 at instruction {pc}"
                            ));
                        }
                        Type::List(Box::new(Type::Int))
                    }
                    L::Take => {
                        if pop_type(&mut state.stack, pc)? != Type::List(Box::new(Type::Int)) {
                            return Err(format!(
                                "{name} indices must be List[Int] at instruction {pc}"
                            ));
                        }
                        Type::List(Box::new(list_item(pop_type(&mut state.stack, pc)?)?))
                    }
                };
                state.stack.push(result);
            }
            Op::Math(function) => {
                for _ in 0..function.arity() {
                    if pop_type(&mut state.stack, pc)? != Type::Float64 {
                        return Err(format!(
                            "math functions require Float64 at instruction {pc}"
                        ));
                    }
                }
                state.stack.push(Type::Float64);
            }
            Op::Codec(function) => {
                let (parameters, result) = codec_signature(*function);
                for expected in parameters.iter().rev() {
                    if pop_type(&mut state.stack, pc)? != *expected {
                        return Err(format!(
                            "{} received an operand of the wrong type at instruction {pc}",
                            function.op_name()
                        ));
                    }
                }
                state.stack.push(result);
            }
            Op::Crypto(function) => {
                let (parameters, result) = crypto_signature(*function);
                for expected in parameters.iter().rev() {
                    if pop_type(&mut state.stack, pc)? != *expected {
                        return Err(format!(
                            "{} received an operand of the wrong type at instruction {pc}",
                            function.op_name()
                        ));
                    }
                }
                state.stack.push(result);
            }
            Op::HttpStream(function) => {
                use guion_model::HttpStreamFunction as Stream;
                let (expected, result): (&[Type], Type) = match function {
                    Stream::Open => (
                        &[
                            Type::Text,
                            Type::Text,
                            Type::Map(Box::new(Type::Text)),
                            Type::Bytes,
                            Type::Int,
                            Type::Text,
                        ],
                        Type::Record("HttpStream".into()),
                    ),
                    Stream::Read => (&[Type::Int, Type::Int, Type::Int], Type::Bytes),
                    Stream::ReadLine => (
                        &[Type::Int, Type::Int, Type::Int],
                        Type::Option(Box::new(Type::Text)),
                    ),
                    Stream::Close => (&[Type::Int], Type::Unit),
                };
                for expected in expected.iter().rev() {
                    if pop_type(&mut state.stack, pc)? != *expected {
                        return Err(format!(
                            "{} received an operand of the wrong type at instruction {pc}",
                            function.op_name()
                        ));
                    }
                }
                state.stack.push(match function {
                    Stream::Close => result,
                    _ => Type::Result(Box::new(result), Box::new(Type::HttpError)),
                });
            }
            Op::Tls(function) => {
                let expected: &[Type] = match function {
                    guion_model::TlsFunction::Connect => {
                        &[Type::Text, Type::Int, Type::Int, Type::Text]
                    }
                    guion_model::TlsFunction::Accept => {
                        &[Type::Int, Type::Int, Type::Text, Type::Text]
                    }
                    guion_model::TlsFunction::ConnectIdentity => &[
                        Type::Text,
                        Type::Int,
                        Type::Int,
                        Type::Text,
                        Type::Text,
                        Type::Text,
                    ],
                    guion_model::TlsFunction::AcceptVerified => {
                        &[Type::Int, Type::Int, Type::Text, Type::Text, Type::Text]
                    }
                    guion_model::TlsFunction::Upgrade => &[
                        Type::Int,
                        Type::Text,
                        Type::Int,
                        Type::Text,
                        Type::Text,
                        Type::Text,
                        Type::Bool,
                    ],
                    guion_model::TlsFunction::ServerEndPoint => &[Type::Int],
                };
                for expected in expected.iter().rev() {
                    if pop_type(&mut state.stack, pc)? != *expected {
                        return Err(format!(
                            "{} received an operand of the wrong type at instruction {pc}",
                            function.op_name()
                        ));
                    }
                }
                state.stack.push(Type::Result(
                    Box::new(match function {
                        guion_model::TlsFunction::ServerEndPoint => Type::Bytes,
                        _ => Type::Int,
                    }),
                    Box::new(Type::List(Box::new(Type::Text))),
                ));
            }
            Op::Net(function) => {
                let (parameters, ok) = net_signature(*function);
                for expected in parameters.iter().rev() {
                    if pop_type(&mut state.stack, pc)? != *expected {
                        return Err(format!(
                            "{} received an operand of the wrong type at instruction {pc}",
                            function.op_name()
                        ));
                    }
                }
                state.stack.push(Type::Result(
                    Box::new(ok),
                    Box::new(Type::List(Box::new(Type::Text))),
                ));
            }
            Op::Process(function) => {
                let texts = Type::List(Box::new(Type::Text));
                match function {
                    guion_model::ProcessFunction::Run => {
                        let stdin = pop_type(&mut state.stack, pc)?;
                        let arguments = pop_type(&mut state.stack, pc)?;
                        let command = pop_type(&mut state.stack, pc)?;
                        if stdin != Type::Text || arguments != texts || command != Type::Text {
                            return Err(format!(
                                "process_run requires Text, List[Text], Text operands at instruction {pc}"
                            ));
                        }
                        state
                            .stack
                            .push(Type::Result(Box::new(texts.clone()), Box::new(texts)));
                    }
                    guion_model::ProcessFunction::Pid | guion_model::ProcessFunction::CoreCount => {
                        state.stack.push(Type::Int)
                    }
                    guion_model::ProcessFunction::SignalPoll => state.stack.push(Type::Text),
                    guion_model::ProcessFunction::StopRequested => state.stack.push(Type::Bool),
                    guion_model::ProcessFunction::Start => {
                        let arguments = pop_type(&mut state.stack, pc)?;
                        let command = pop_type(&mut state.stack, pc)?;
                        if arguments != texts || command != Type::Text {
                            return Err(format!(
                                "start_process requires Text and List[Text] operands at instruction {pc}"
                            ));
                        }
                        state
                            .stack
                            .push(Type::Result(Box::new(Type::Int), Box::new(texts)));
                    }
                    guion_model::ProcessFunction::Line => {
                        if pop_type(&mut state.stack, pc)? != Type::Int {
                            return Err(format!(
                                "process_line requires an Int handle at instruction {pc}"
                            ));
                        }
                        state.stack.push(Type::Option(Box::new(Type::Text)));
                    }
                    guion_model::ProcessFunction::Write => {
                        let text = pop_type(&mut state.stack, pc)?;
                        let handle = pop_type(&mut state.stack, pc)?;
                        if text != Type::Text || handle != Type::Int {
                            return Err(format!(
                                "process_write requires an Int handle and Text at instruction {pc}"
                            ));
                        }
                        state
                            .stack
                            .push(Type::Result(Box::new(Type::Unit), Box::new(texts)));
                    }
                    guion_model::ProcessFunction::CloseInput => {
                        if pop_type(&mut state.stack, pc)? != Type::Int {
                            return Err(format!(
                                "process_close_input requires an Int handle at instruction {pc}"
                            ));
                        }
                        state
                            .stack
                            .push(Type::Result(Box::new(Type::Unit), Box::new(texts)));
                    }
                    guion_model::ProcessFunction::Wait => {
                        if pop_type(&mut state.stack, pc)? != Type::Int {
                            return Err(format!(
                                "process_wait requires an Int handle at instruction {pc}"
                            ));
                        }
                        state
                            .stack
                            .push(Type::Result(Box::new(texts.clone()), Box::new(texts)));
                    }
                }
            }
            Op::Document(function) => {
                for want in function.operand_types().iter().rev() {
                    if &pop_type(&mut state.stack, pc)? != want {
                        return Err(format!(
                            "{} has the wrong operand types at instruction {pc}",
                            function.op_name()
                        ));
                    }
                }
                state.stack.push(function.result_type());
            }
            Op::Html(function) => {
                for want in function.operand_types().iter().rev() {
                    if &pop_type(&mut state.stack, pc)? != want {
                        return Err(format!(
                            "{} has the wrong operand types at instruction {pc}",
                            function.op_name()
                        ));
                    }
                }
                state.stack.push(function.result_type());
            }
            Op::Xml(function) => {
                for want in function.operand_types().iter().rev() {
                    if &pop_type(&mut state.stack, pc)? != want {
                        return Err(format!(
                            "{} has the wrong operand types at instruction {pc}",
                            function.op_name()
                        ));
                    }
                }
                state.stack.push(function.result_type());
            }
            Op::Frames(function) => {
                for want in function.operand_types().iter().rev() {
                    if &pop_type(&mut state.stack, pc)? != want {
                        return Err(format!(
                            "{} has the wrong operand types at instruction {pc}",
                            function.op_name()
                        ));
                    }
                }
                state.stack.push(function.result_type());
            }
            Op::Parquet(function) => {
                for want in function.operand_types().iter().rev() {
                    if &pop_type(&mut state.stack, pc)? != want {
                        return Err(format!(
                            "{} has the wrong operand types at instruction {pc}",
                            function.op_name()
                        ));
                    }
                }
                state.stack.push(function.result_type());
            }
            Op::Charset(function) => {
                for want in function.operand_types().iter().rev() {
                    if &pop_type(&mut state.stack, pc)? != want {
                        return Err(format!(
                            "{} has the wrong operand types at instruction {pc}",
                            function.op_name()
                        ));
                    }
                }
                state.stack.push(function.result_type());
            }
            Op::Regex(function) => {
                for want in function.operand_types().iter().rev() {
                    if &pop_type(&mut state.stack, pc)? != want {
                        return Err(format!(
                            "{} has the wrong operand types at instruction {pc}",
                            function.op_name()
                        ));
                    }
                }
                state.stack.push(regex_result_type(*function));
            }
            Op::Zstd(function) => {
                let expected = zstd_operand_types(*function);
                for want in expected.iter().rev() {
                    if &pop_type(&mut state.stack, pc)? != want {
                        return Err(format!(
                            "{} has the wrong operand types at instruction {pc}",
                            function.op_name()
                        ));
                    }
                }
                state.stack.push(Type::Result(
                    Box::new(Type::Bytes),
                    Box::new(Type::Record("StdError".into())),
                ));
            }
            Op::Brotli(function) => {
                let expected = brotli_operand_types(*function);
                for want in expected.iter().rev() {
                    if &pop_type(&mut state.stack, pc)? != want {
                        return Err(format!(
                            "{} has the wrong operand types at instruction {pc}",
                            function.op_name()
                        ));
                    }
                }
                if *function == guion_model::BrotliFunction::Compress {
                    state.stack.push(Type::Bytes);
                } else {
                    state.stack.push(Type::Result(
                        Box::new(Type::Bytes),
                        Box::new(Type::Record("StdError".into())),
                    ));
                }
            }
            Op::Deflate(function) => {
                use guion_model::DeflateFunction as D;
                let expected: Vec<Type> = match function {
                    D::GzipCompressLevel | D::ZlibCompressLevel | D::Compress | D::Decompress => {
                        vec![Type::Bytes, Type::Int]
                    }
                    D::Crc32 | D::Adler32 => vec![Type::Bytes],
                    D::Crc32Update | D::Adler32Update => vec![Type::Int, Type::Bytes],
                    D::ZlibCompressDict
                    | D::ZlibDecompressDict
                    | D::CompressDict
                    | D::DecompressDict => vec![Type::Bytes, Type::Bytes, Type::Int],
                };
                for want in expected.iter().rev() {
                    if &pop_type(&mut state.stack, pc)? != want {
                        return Err(format!(
                            "{} has the wrong operand types at instruction {pc}",
                            function.op_name()
                        ));
                    }
                }
                match function {
                    D::Crc32 | D::Adler32 | D::Crc32Update | D::Adler32Update => {
                        state.stack.push(Type::Int)
                    }
                    _ => state.stack.push(Type::Result(
                        Box::new(Type::Bytes),
                        Box::new(Type::Record("StdError".into())),
                    )),
                }
            }
            Op::Bzip2(function) => {
                let expected = bzip2_operand_types(*function);
                for want in expected.iter().rev() {
                    if &pop_type(&mut state.stack, pc)? != want {
                        return Err(format!(
                            "{} has the wrong operand types at instruction {pc}",
                            function.op_name()
                        ));
                    }
                }
                if *function == guion_model::Bzip2Function::Compress {
                    state.stack.push(Type::Bytes);
                } else {
                    state.stack.push(Type::Result(
                        Box::new(Type::Bytes),
                        Box::new(Type::Record("StdError".into())),
                    ));
                }
            }
            Op::Xz(function) => {
                let expected = xz_operand_types(*function);
                for want in expected.iter().rev() {
                    if &pop_type(&mut state.stack, pc)? != want {
                        return Err(format!(
                            "{} has the wrong operand types at instruction {pc}",
                            function.op_name()
                        ));
                    }
                }
                if *function == guion_model::XzFunction::Compress {
                    state.stack.push(Type::Bytes);
                } else {
                    state.stack.push(Type::Result(
                        Box::new(Type::Bytes),
                        Box::new(Type::Record("StdError".into())),
                    ));
                }
            }
            Op::Archive(function) => {
                use guion_model::ArchiveFunction as A;
                let list = |item: Type| Type::List(Box::new(item));
                let expected: Vec<Type> = match function {
                    A::ZipListBytes => vec![Type::Bytes, Type::Text],
                    A::ZipReadEntryBytes => {
                        vec![Type::Bytes, Type::Text, Type::Int, Type::Text]
                    }
                    A::ZipPack => vec![
                        list(Type::Text),
                        list(Type::Bytes),
                        list(Type::Int),
                        list(Type::Int),
                        list(Type::Text),
                        Type::Int,
                        Type::Text,
                    ],
                    A::ZipSafePath => vec![Type::Text],
                    A::ZipPackMethod => vec![
                        list(Type::Text),
                        list(Type::Bytes),
                        list(Type::Int),
                        list(Type::Int),
                        list(Type::Text),
                        Type::Text,
                        Type::Int,
                        Type::Text,
                    ],
                };
                for want in expected.iter().rev() {
                    if &pop_type(&mut state.stack, pc)? != want {
                        return Err(format!(
                            "{} has the wrong operand types at instruction {pc}",
                            function.op_name()
                        ));
                    }
                }
                let ok = match function {
                    A::ZipListBytes => list(Type::Text),
                    A::ZipReadEntryBytes | A::ZipPack | A::ZipPackMethod => Type::Bytes,
                    A::ZipSafePath => Type::Text,
                };
                state.stack.push(Type::Result(
                    Box::new(ok),
                    Box::new(Type::Record("StdError".into())),
                ));
            }
            Op::Fs(function) => {
                for _ in 0..function.arity() {
                    if pop_type(&mut state.stack, pc)? != Type::Text {
                        return Err(format!(
                            "{} requires Text paths at instruction {pc}",
                            function.op_name()
                        ));
                    }
                }
                state.stack.push(fs_result_type(*function));
            }
            Op::IntToFloat => {
                if pop_type(&mut state.stack, pc)? != Type::Int {
                    return Err(format!("int_to_float requires Int at instruction {pc}"));
                }
                state.stack.push(Type::Float64);
            }
            Op::FloatToInt => {
                if pop_type(&mut state.stack, pc)? != Type::Float64 {
                    return Err(format!("float_to_int requires Float64 at instruction {pc}"));
                }
                state.stack.push(Type::Int);
            }
            Op::NumberToText => {
                if !matches!(pop_type(&mut state.stack, pc)?, Type::Int | Type::Float64) {
                    return Err(format!(
                        "number-to-text conversion requires Int or Float64 at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Text);
            }
            Op::RandomMix | Op::RandomSeed | Op::RandomAdvance | Op::RandomBits => {
                if pop_type(&mut state.stack, pc)? != Type::Int {
                    return Err(format!("random state requires Int at instruction {pc}"));
                }
                state.stack.push(Type::Int);
            }
            Op::RandomUnitFloat => {
                if pop_type(&mut state.stack, pc)? != Type::Int {
                    return Err(format!("random state requires Int at instruction {pc}"));
                }
                state.stack.push(Type::Float64);
            }
            Op::RandomBelow => {
                if pop_type(&mut state.stack, pc)? != Type::Int
                    || pop_type(&mut state.stack, pc)? != Type::Int
                {
                    return Err(format!(
                        "random_below requires Int operands at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Int);
            }
            Op::ListPush => {
                let value = pop_type(&mut state.stack, pc)?;
                match pop_type(&mut state.stack, pc)? {
                    Type::List(item) if *item == value => state.stack.push(Type::List(item)),
                    _ => {
                        return Err(format!(
                            "list_push requires a matching List item at instruction {pc}"
                        ));
                    }
                }
            }
            Op::ListSet => {
                let value = pop_type(&mut state.stack, pc)?;
                if pop_type(&mut state.stack, pc)? != Type::Int {
                    return Err(format!("list_set index requires Int at instruction {pc}"));
                }
                match pop_type(&mut state.stack, pc)? {
                    Type::List(item) if *item == value => state.stack.push(Type::List(item)),
                    _ => {
                        return Err(format!(
                            "list_set requires a matching List item at instruction {pc}"
                        ));
                    }
                }
            }
            Op::IntegerDivide | Op::FloorDivide | Op::Remainder => {
                if pop_type(&mut state.stack, pc)? != Type::Int
                    || pop_type(&mut state.stack, pc)? != Type::Int
                {
                    return Err(format!("integer division requires Int at instruction {pc}"));
                }
                state.stack.push(Type::Int);
            }
            Op::Negate => {
                let ty = pop_type(&mut state.stack, pc)?;
                if !matches!(ty, Type::Int | Type::Float64) {
                    return Err(format!("negation requires Int at instruction {pc}"));
                }
                state.stack.push(ty);
            }
            Op::Not => {
                if pop_type(&mut state.stack, pc)? != Type::Bool {
                    return Err(format!("not requires Bool at instruction {pc}"));
                }
                state.stack.push(Type::Bool);
            }
            Op::Equal | Op::NotEqual => {
                let right = pop_type(&mut state.stack, pc)?;
                let left = pop_type(&mut state.stack, pc)?;
                if left != right {
                    return Err(format!(
                        "equality operands have different types at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Bool);
            }
            Op::Less | Op::LessEqual | Op::Greater | Op::GreaterEqual => {
                let right = pop_type(&mut state.stack, pc)?;
                let left = pop_type(&mut state.stack, pc)?;
                if left != right
                    || !matches!(left, Type::Int | Type::Text | Type::Float64 | Type::Bool)
                {
                    return Err(format!("invalid comparison operands at instruction {pc}"));
                }
                if left == Type::Bool && artifact.format_version < 108 {
                    return Err(format!(
                        "ordering Bool values requires artifact format 108 (instruction {pc})"
                    ));
                }
                state.stack.push(Type::Bool);
            }
            Op::Length => {
                if !matches!(
                    pop_type(&mut state.stack, pc)?,
                    Type::List(_) | Type::Map(_) | Type::Bytes | Type::Text
                ) {
                    return Err(format!(
                        "len requires List, Map, Bytes, or Text at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Int);
            }
            Op::TextChars => {
                if pop_type(&mut state.stack, pc)? != Type::Text {
                    return Err(format!("text_chars requires Text at instruction {pc}"));
                }
                state.stack.push(Type::List(Box::new(Type::Text)));
            }
            Op::TextSlice => {
                if pop_type(&mut state.stack, pc)? != Type::Int
                    || pop_type(&mut state.stack, pc)? != Type::Int
                    || pop_type(&mut state.stack, pc)? != Type::Text
                {
                    return Err(format!(
                        "text_slice requires Text and Int start/end bounds at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Text);
            }
            Op::TextJoin => {
                let delimiter = pop_type(&mut state.stack, pc)?;
                let values = pop_type(&mut state.stack, pc)?;
                if delimiter != Type::Text || values != Type::List(Box::new(Type::Text)) {
                    return Err(format!(
                        "text_join_native requires List[Text] and Text at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Text);
            }
            Op::TextFind => {
                if pop_type(&mut state.stack, pc)? != Type::Int
                    || pop_type(&mut state.stack, pc)? != Type::Text
                    || pop_type(&mut state.stack, pc)? != Type::Text
                {
                    return Err(format!(
                        "text_find requires Text, Text and an Int start at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Int);
            }
            Op::TextSplit => {
                if pop_type(&mut state.stack, pc)? != Type::Text
                    || pop_type(&mut state.stack, pc)? != Type::Text
                {
                    return Err(format!(
                        "text_split_native requires Text and Text at instruction {pc}"
                    ));
                }
                state.stack.push(Type::List(Box::new(Type::Text)));
            }
            Op::TextReplace => {
                if pop_type(&mut state.stack, pc)? != Type::Text
                    || pop_type(&mut state.stack, pc)? != Type::Text
                    || pop_type(&mut state.stack, pc)? != Type::Text
                {
                    return Err(format!(
                        "text_replace_native requires three Text arguments at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Text);
            }
            Op::TextTrim => {
                if pop_type(&mut state.stack, pc)? != Type::Text {
                    return Err(format!(
                        "text_trim_native requires Text at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Text);
            }
            Op::BytesFromInts => {
                if pop_type(&mut state.stack, pc)? != Type::List(Box::new(Type::Int)) {
                    return Err(format!(
                        "bytes_from_ints requires List[Int] at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Bytes);
            }
            Op::BytesFromText => {
                if pop_type(&mut state.stack, pc)? != Type::Text {
                    return Err(format!("bytes_from_text requires Text at instruction {pc}"));
                }
                state.stack.push(Type::Bytes);
            }
            Op::BytesJoin => {
                if pop_type(&mut state.stack, pc)? != Type::List(Box::new(Type::Bytes)) {
                    return Err(format!(
                        "bytes_join requires List[Bytes] at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Bytes);
            }
            Op::Float64Bits => {
                if pop_type(&mut state.stack, pc)? != Type::Float64 {
                    return Err(format!("float64_bits requires Float64 at instruction {pc}"));
                }
                state.stack.push(Type::Int);
            }
            Op::Index => {
                let index = pop_type(&mut state.stack, pc)?;
                match pop_type(&mut state.stack, pc)? {
                    Type::List(item) if index == Type::Int => state.stack.push(*item),
                    Type::Map(item) if index == Type::Text => state.stack.push(*item),
                    Type::Text if index == Type::Int => state.stack.push(Type::Text),
                    _ => {
                        return Err(format!(
                            "index requires List[Int], Map[Text, T], or Text[Int] at instruction {pc}"
                        ));
                    }
                }
            }
            Op::MakeList(count) => {
                let mut item_type = None;
                for _ in 0..*count {
                    let ty = pop_type(&mut state.stack, pc)?;
                    if item_type.as_ref().is_some_and(|expected| expected != &ty) {
                        return Err(format!(
                            "list items have different types at instruction {pc}"
                        ));
                    }
                    item_type = Some(ty);
                }
                state
                    .stack
                    .push(Type::List(Box::new(item_type.unwrap_or(Type::Unit))));
            }
            Op::MakeMap(count) => {
                let mut item_type = None;
                for _ in 0..*count {
                    let value_type = pop_type(&mut state.stack, pc)?;
                    if pop_type(&mut state.stack, pc)? != Type::Text {
                        return Err(format!("map key requires Text at instruction {pc}"));
                    }
                    if item_type
                        .as_ref()
                        .is_some_and(|expected| expected != &value_type)
                    {
                        return Err(format!(
                            "map values have different types at instruction {pc}"
                        ));
                    }
                    item_type = Some(value_type);
                }
                state
                    .stack
                    .push(Type::Map(Box::new(item_type.unwrap_or(Type::Unit))));
            }
            Op::MakeTypedList(item) => {
                state.stack.push(Type::List(Box::new(item.clone())));
            }
            Op::MakeTypedMap(item) => {
                state.stack.push(Type::Map(Box::new(item.clone())));
            }
            Op::MakeRecord(record_index, count) => {
                let record = artifact.records.get(*record_index).ok_or_else(|| {
                    format!("record constructor references missing record at instruction {pc}")
                })?;
                if count != &record.fields.len() {
                    return Err(format!(
                        "record constructor has invalid field count at instruction {pc}"
                    ));
                }
                for field in record.fields.iter().rev() {
                    if pop_type(&mut state.stack, pc)? != field.ty {
                        return Err(format!(
                            "record constructor field type mismatch at instruction {pc}"
                        ));
                    }
                }
                state.stack.push(Type::Record(record.name.to_string()));
            }
            Op::GetField(record_index, field_index) => {
                let record = artifact.records.get(*record_index).ok_or_else(|| {
                    format!("field access references missing record at instruction {pc}")
                })?;
                let field = record.fields.get(*field_index).ok_or_else(|| {
                    format!("field access references missing field at instruction {pc}")
                })?;
                if pop_type(&mut state.stack, pc)? != Type::Record(record.name.to_string()) {
                    return Err(format!(
                        "field access record type mismatch at instruction {pc}"
                    ));
                }
                state.stack.push(field.ty.clone());
            }
            Op::MapKeys => {
                if !matches!(pop_type(&mut state.stack, pc)?, Type::Map(_)) {
                    return Err(format!("map keys requires Map at instruction {pc}"));
                }
                state.stack.push(Type::List(Box::new(Type::Text)));
            }
            Op::MapSet => {
                let value_type = pop_type(&mut state.stack, pc)?;
                if pop_type(&mut state.stack, pc)? != Type::Text {
                    return Err(format!("map_set key requires Text at instruction {pc}"));
                }
                let Type::Map(item_type) = pop_type(&mut state.stack, pc)? else {
                    return Err(format!("map_set requires Map at instruction {pc}"));
                };
                if value_type != *item_type {
                    return Err(format!(
                        "map_set value has the wrong type at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Map(item_type));
            }
            Op::MapRecordGet(record_index, field_index, nested) => {
                if *nested && pop_type(&mut state.stack, pc)? != Type::Text {
                    return Err(format!(
                        "map_record_get nested key requires Text at instruction {pc}"
                    ));
                }
                if pop_type(&mut state.stack, pc)? != Type::Text {
                    return Err(format!(
                        "map_record_get key requires Text at instruction {pc}"
                    ));
                }
                let record = artifact.records.get(*record_index).ok_or_else(|| {
                    format!("map_record_get references missing record at instruction {pc}")
                })?;
                let field = record.fields.get(*field_index).ok_or_else(|| {
                    format!("map_record_get references missing field at instruction {pc}")
                })?;
                let Type::Map(item_type) = pop_type(&mut state.stack, pc)? else {
                    return Err(format!("map_record_get requires Map at instruction {pc}"));
                };
                let value_type = if *nested {
                    let Type::Map(record_type) = item_type.as_ref() else {
                        return Err(format!(
                            "nested map_record_get requires Map of Maps at instruction {pc}"
                        ));
                    };
                    record_type.as_ref()
                } else {
                    item_type.as_ref()
                };
                if *value_type != Type::Record(record.name.to_string()) {
                    return Err(format!(
                        "map_record_get value type does not match record at instruction {pc}"
                    ));
                }
                state.stack.push(field.ty.clone());
            }
            Op::MapRecordSet(record_index, field_index, nested) => {
                let value_type = pop_type(&mut state.stack, pc)?;
                if *nested && pop_type(&mut state.stack, pc)? != Type::Text {
                    return Err(format!(
                        "map_record_set nested key requires Text at instruction {pc}"
                    ));
                }
                if pop_type(&mut state.stack, pc)? != Type::Text {
                    return Err(format!(
                        "map_record_set key requires Text at instruction {pc}"
                    ));
                }
                let record = artifact.records.get(*record_index).ok_or_else(|| {
                    format!("map_record_set references missing record at instruction {pc}")
                })?;
                let field = record.fields.get(*field_index).ok_or_else(|| {
                    format!("map_record_set references missing field at instruction {pc}")
                })?;
                let Type::Map(item_type) = pop_type(&mut state.stack, pc)? else {
                    return Err(format!("map_record_set requires Map at instruction {pc}"));
                };
                let record_type = if *nested {
                    let Type::Map(record_type) = item_type.as_ref() else {
                        return Err(format!(
                            "nested map_record_set requires Map of Maps at instruction {pc}"
                        ));
                    };
                    record_type.as_ref()
                } else {
                    item_type.as_ref()
                };
                if *record_type != Type::Record(record.name.to_string()) || value_type != field.ty {
                    return Err(format!(
                        "map_record_set types do not match record field at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Map(item_type));
            }
            Op::MapHas => {
                if pop_type(&mut state.stack, pc)? != Type::Text {
                    return Err(format!("map_has key requires Text at instruction {pc}"));
                }
                if !matches!(pop_type(&mut state.stack, pc)?, Type::Map(_)) {
                    return Err(format!("map_has requires Map at instruction {pc}"));
                }
                state.stack.push(Type::Bool);
            }
            Op::Call(target, argc) => {
                let callee = artifact.functions.get(*target).ok_or_else(|| {
                    format!("call references missing function at instruction {pc}")
                })?;
                if argc != &callee.parameters.len() {
                    return Err(format!("call argument count mismatch at instruction {pc}"));
                }
                for expected in callee.parameters.iter().rev() {
                    if &pop_type(&mut state.stack, pc)? != expected {
                        return Err(format!("call argument type mismatch at instruction {pc}"));
                    }
                }
                state.stack.push(callee.result.clone());
            }
            Op::HostCall(target, argc) => {
                let external = artifact.externals.get(*target).ok_or_else(|| {
                    format!("host call references missing declaration at instruction {pc}")
                })?;
                if external.kind != ExternalKind::Host {
                    return Err(format!(
                        "host call targets a declaration that is not a host function at instruction {pc}"
                    ));
                }
                if argc != &external.parameters.len() {
                    return Err(format!(
                        "host call argument count mismatch at instruction {pc}"
                    ));
                }
                for expected in external.parameters.iter().rev() {
                    if &pop_type(&mut state.stack, pc)? != expected {
                        return Err(format!(
                            "host call argument type mismatch at instruction {pc}"
                        ));
                    }
                }
                state.stack.push(external.result.clone());
            }
            Op::PythonCall(target, argc) => {
                let external = artifact.externals.get(*target).ok_or_else(|| {
                    format!("Python call references missing declaration at instruction {pc}")
                })?;
                if external.kind != ExternalKind::Python {
                    return Err(format!(
                        "Python call targets a declaration that is not Python at instruction {pc}"
                    ));
                }
                if argc != &external.parameters.len() {
                    return Err(format!(
                        "Python call argument count mismatch at instruction {pc}"
                    ));
                }
                for expected in external.parameters.iter().rev() {
                    if &pop_type(&mut state.stack, pc)? != expected {
                        return Err(format!(
                            "Python call argument type mismatch at instruction {pc}"
                        ));
                    }
                }
                state.stack.push(external.result.clone());
            }
            Op::PythonCallKw(target, positional_count, keyword_names) => {
                let external = artifact.externals.get(*target).ok_or_else(|| {
                    format!("Python call references missing declaration at instruction {pc}")
                })?;
                if external.kind != ExternalKind::Python {
                    return Err(format!(
                        "Python call targets a declaration that is not Python at instruction {pc}"
                    ));
                }
                if *positional_count > external.parameters.len()
                    || positional_count + keyword_names.len() > external.parameters.len()
                {
                    return Err(format!(
                        "Python keyword call has too many arguments at instruction {pc}"
                    ));
                }
                let mut supplied = HashSet::new();
                for name in keyword_names {
                    let index = external
                        .parameter_names
                        .iter()
                        .position(|parameter| parameter == name)
                        .ok_or_else(|| {
                            format!("Python call uses an unknown keyword at instruction {pc}")
                        })?;
                    if index < *positional_count || !supplied.insert(index) {
                        return Err(format!(
                            "Python call has a duplicate keyword at instruction {pc}"
                        ));
                    }
                }
                for name in keyword_names.iter().rev() {
                    let index = external
                        .parameter_names
                        .iter()
                        .position(|parameter| parameter == name)
                        .unwrap();
                    if pop_type(&mut state.stack, pc)? != external.parameters[index] {
                        return Err(format!(
                            "Python keyword argument type mismatch at instruction {pc}"
                        ));
                    }
                }
                for expected in external.parameters[..*positional_count].iter().rev() {
                    if pop_type(&mut state.stack, pc)? != *expected {
                        return Err(format!(
                            "Python positional argument type mismatch at instruction {pc}"
                        ));
                    }
                }
                state.stack.push(external.result.clone());
            }
            Op::TogetherEnter | Op::TogetherExit => {}
            Op::ChannelNew(item) => {
                if pop_type(&mut state.stack, pc)? != Type::Int {
                    return Err(format!("channel capacity must be Int at instruction {pc}"));
                }
                if item.contains_channel() {
                    return Err(format!(
                        "a channel cannot carry a channel at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Channel(Box::new(item.clone())));
            }
            Op::ChannelSend => {
                let value = pop_type(&mut state.stack, pc)?;
                let Type::Channel(item) = pop_type(&mut state.stack, pc)? else {
                    return Err(format!("send needs a channel at instruction {pc}"));
                };
                if value != *item {
                    return Err(format!("send value type mismatch at instruction {pc}"));
                }
                state.stack.push(Type::Result(
                    Box::new(Type::Unit),
                    Box::new(Type::TaskError),
                ));
            }
            Op::ChannelReceive => {
                let Type::Channel(item) = pop_type(&mut state.stack, pc)? else {
                    return Err(format!("receive needs a channel at instruction {pc}"));
                };
                state.stack.push(Type::Option(item));
            }
            Op::ChannelClose => {
                if !matches!(pop_type(&mut state.stack, pc)?, Type::Channel(_)) {
                    return Err(format!("close needs a channel at instruction {pc}"));
                }
                state.stack.push(Type::Unit);
            }
            Op::FirstReady(record_index) | Op::FirstValue(record_index) => {
                if pop_type(&mut state.stack, pc)? != Type::Int {
                    return Err(format!("time limit must be Int at instruction {pc}"));
                }
                let Type::List(item) = pop_type(&mut state.stack, pc)? else {
                    return Err(format!("a list is needed at instruction {pc}"));
                };
                let payload = match (&instruction.op, *item) {
                    (Op::FirstReady(_), Type::Task(result)) => {
                        Some(Type::Result(result, Box::new(Type::TaskError)))
                    }
                    (Op::FirstValue(_), Type::Channel(value)) => Some(Type::Option(value)),
                    _ => None,
                };
                let record = artifact.records.get(*record_index).ok_or_else(|| {
                    format!("first_ready or first_value references a missing record at instruction {pc}")
                })?;
                let shaped = record.fields.len() == 2
                    && record.fields[0].ty == Type::Int
                    && payload.as_ref() == Some(&record.fields[1].ty);
                if !shaped {
                    return Err(format!(
                        "first_ready needs tasks and first_value needs channels, and a Ready record of their result, at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Option(Box::new(Type::Record(
                    record.name.to_string(),
                ))));
            }
            Op::TaskWait => {
                let Type::Task(item) = pop_type(&mut state.stack, pc)? else {
                    return Err(format!("wait needs a task at instruction {pc}"));
                };
                state
                    .stack
                    .push(Type::Result(item, Box::new(Type::TaskError)));
            }
            Op::TaskWaitWithin => {
                if pop_type(&mut state.stack, pc)? != Type::Int {
                    return Err(format!(
                        "wait_within needs Int milliseconds at instruction {pc}"
                    ));
                }
                let Type::Task(item) = pop_type(&mut state.stack, pc)? else {
                    return Err(format!("wait_within needs a task at instruction {pc}"));
                };
                state
                    .stack
                    .push(Type::Result(item, Box::new(Type::TaskError)));
            }
            Op::MakeFn(target) => {
                let callee = artifact.functions.get(*target).ok_or_else(|| {
                    format!("function value references missing function at instruction {pc}")
                })?;
                state.stack.push(Type::Fn(
                    callee.parameters.clone(),
                    Box::new(callee.result.clone()),
                ));
            }
            Op::MakeClosure(target, captured) => {
                let callee = artifact.functions.get(*target).ok_or_else(|| {
                    format!("closure references missing function at instruction {pc}")
                })?;
                if *captured > callee.parameters.len() {
                    return Err(format!(
                        "closure captures more values than its function takes at instruction {pc}"
                    ));
                }
                for expected in callee.parameters[..*captured].iter().rev() {
                    if pop_type(&mut state.stack, pc)? != *expected {
                        return Err(format!(
                            "closure captured value type mismatch at instruction {pc}"
                        ));
                    }
                }
                state.stack.push(Type::Fn(
                    callee.parameters[*captured..].to_vec(),
                    Box::new(callee.result.clone()),
                ));
            }
            Op::CallFn(argc) => {
                let Type::Fn(parameters, result) = pop_type(&mut state.stack, pc)? else {
                    return Err(format!("call through a non-function at instruction {pc}"));
                };
                if parameters.len() != *argc {
                    return Err(format!(
                        "function value call argument count mismatch at instruction {pc}"
                    ));
                }
                for expected in parameters.iter().rev() {
                    if pop_type(&mut state.stack, pc)? != *expected {
                        return Err(format!(
                            "function value call argument type mismatch at instruction {pc}"
                        ));
                    }
                }
                state.stack.push(*result);
            }
            Op::HigherOrder(kind) => {
                use guion_model::HigherOrderKind as Kind;
                let name = kind.name();
                let mut worker_limit = false;
                if *kind == Kind::TryParallelMap {
                    if pop_type(&mut state.stack, pc)? != Type::Record("Workers".into()) {
                        return Err(format!(
                            "try_parallel_map limits must be Workers at instruction {pc}"
                        ));
                    }
                    worker_limit = true;
                }
                if *kind == Kind::ParallelMap {
                    if pop_type(&mut state.stack, pc)? != Type::Int {
                        return Err(format!(
                            "parallel worker limit must be Int at instruction {pc}"
                        ));
                    }
                    worker_limit = true;
                }
                let Type::Fn(parameters, result) = pop_type(&mut state.stack, pc)? else {
                    return Err(format!("{name} needs a function value at instruction {pc}"));
                };
                let result = *result;
                let initial = if *kind == Kind::FoldList {
                    Some(pop_type(&mut state.stack, pc)?)
                } else {
                    None
                };
                let input = pop_type(&mut state.stack, pc)?;
                let bad_shape =
                    || format!("{name} function has the wrong type at instruction {pc}");
                let output = match kind {
                    Kind::SortBy | Kind::SortByKey | Kind::SortByIntKey => {
                        let Type::List(item) = input else {
                            return Err(format!("{name} input must be a List at instruction {pc}"));
                        };
                        let fits = match kind {
                            Kind::SortBy => {
                                parameters.len() == 2
                                    && parameters[0] == parameters[1]
                                    && result == Type::Int
                            }
                            Kind::SortByKey => parameters.len() == 1 && is_sort_key_type(&result),
                            _ => parameters.len() == 1 && result == Type::Int,
                        };
                        if !fits || *item != parameters[0] {
                            return Err(bad_shape());
                        }
                        Type::List(item)
                    }
                    Kind::MergeSortedByIntKey => {
                        let Type::List(feed) = input else {
                            return Err(format!(
                                "{name} input must be a List of Lists at instruction {pc}"
                            ));
                        };
                        let Type::List(item) = *feed else {
                            return Err(format!(
                                "{name} input must be a List of Lists at instruction {pc}"
                            ));
                        };
                        if parameters.len() != 1 || result != Type::Int || *item != parameters[0] {
                            return Err(bad_shape());
                        }
                        Type::List(item)
                    }
                    Kind::ParallelMap => {
                        let Type::List(item) = input else {
                            return Err(format!("parallel input must be List at instruction {pc}"));
                        };
                        if parameters.len() != 1
                            || *item != parameters[0]
                            || !worker_limit
                            || type_contains_native_resource(&parameters[0])
                            || type_contains_native_resource(&result)
                        {
                            return Err(bad_shape());
                        }
                        Type::Result(
                            Box::new(Type::List(Box::new(result))),
                            Box::new(Type::TaskError),
                        )
                    }
                    Kind::TryParallelMap => {
                        let Type::List(item) = input else {
                            return Err(format!("parallel input must be List at instruction {pc}"));
                        };
                        if parameters.len() != 1
                            || *item != parameters[0]
                            || !worker_limit
                            || type_contains_native_resource(&parameters[0])
                            || type_contains_native_resource(&result)
                        {
                            return Err(bad_shape());
                        }
                        Type::List(Box::new(Type::Result(
                            Box::new(result),
                            Box::new(Type::TaskError),
                        )))
                    }
                    Kind::StartTask => {
                        if parameters.len() != 1
                            || input != parameters[0]
                            || type_contains_native_resource(&parameters[0])
                            || type_contains_native_resource(&result)
                        {
                            return Err(bad_shape());
                        }
                        Type::Task(Box::new(result))
                    }
                    Kind::MapList => {
                        let Type::List(item) = input else {
                            return Err(format!("{name} input must be a List at instruction {pc}"));
                        };
                        if parameters.len() != 1 || *item != parameters[0] {
                            return Err(bad_shape());
                        }
                        Type::List(Box::new(result))
                    }
                    Kind::TryMapList => {
                        let Type::List(item) = input else {
                            return Err(format!("{name} input must be a List at instruction {pc}"));
                        };
                        if parameters.len() != 1 || *item != parameters[0] {
                            return Err(bad_shape());
                        }
                        Type::List(Box::new(Type::Result(
                            Box::new(result),
                            Box::new(Type::TaskError),
                        )))
                    }
                    Kind::FilterList | Kind::AnyList | Kind::AllList => {
                        let Type::List(item) = input else {
                            return Err(format!("{name} input must be a List at instruction {pc}"));
                        };
                        if parameters.len() != 1 || *item != parameters[0] || result != Type::Bool {
                            return Err(bad_shape());
                        }
                        if *kind == Kind::FilterList {
                            Type::List(item)
                        } else {
                            Type::Bool
                        }
                    }
                    Kind::FoldList => {
                        let Type::List(item) = input else {
                            return Err(format!("{name} input must be a List at instruction {pc}"));
                        };
                        let initial = initial.expect("fold pops its initial value");
                        if parameters.len() != 2
                            || parameters[0] != initial
                            || parameters[1] != *item
                            || result != initial
                        {
                            return Err(bad_shape());
                        }
                        result
                    }
                };
                state.stack.push(output);
            }
            Op::ParallelMap(target) => {
                let callee = artifact.functions.get(*target).ok_or_else(|| {
                    format!("parallel_map references missing function at instruction {pc}")
                })?;
                if callee.parameters.len() != 1 {
                    return Err(format!(
                        "parallel worker must take one argument at instruction {pc}"
                    ));
                }
                if type_contains_native_resource(&callee.parameters[0])
                    || type_contains_native_resource(&callee.result)
                {
                    return Err(format!(
                        "parallel workers cannot accept or return native resources at instruction {pc}"
                    ));
                }
                if pop_type(&mut state.stack, pc)? != Type::Int {
                    return Err(format!(
                        "parallel worker limit must be Int at instruction {pc}"
                    ));
                }
                let Type::List(item) = pop_type(&mut state.stack, pc)? else {
                    return Err(format!("parallel input must be List at instruction {pc}"));
                };
                if *item != callee.parameters[0] {
                    return Err(format!(
                        "parallel input type differs from worker parameter at instruction {pc}"
                    ));
                }
                if type_contains_native_resource(&item) {
                    return Err(format!(
                        "parallel inputs cannot contain native resources at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Result(
                    Box::new(Type::List(Box::new(callee.result.clone()))),
                    Box::new(Type::TaskError),
                ));
            }
            Op::SortBy(target) => {
                let comparator = artifact.functions.get(*target).ok_or_else(|| {
                    format!("sort_by references missing comparator at instruction {pc}")
                })?;
                if comparator.parameters.len() != 2
                    || comparator.parameters[0] != comparator.parameters[1]
                    || comparator.result != Type::Int
                {
                    return Err(format!(
                        "sort comparator must have type (T, T) -> Int at instruction {pc}"
                    ));
                }
                let Type::List(item) = pop_type(&mut state.stack, pc)? else {
                    return Err(format!("sort_by input must be a List at instruction {pc}"));
                };
                if *item != comparator.parameters[0] {
                    return Err(format!(
                        "sort comparator parameter type differs from list item at instruction {pc}"
                    ));
                }
                state.stack.push(Type::List(item));
            }
            Op::SortNatural => {
                let Type::List(item) = pop_type(&mut state.stack, pc)? else {
                    return Err(format!("sort input must be a List at instruction {pc}"));
                };
                if !is_sort_key_type(&item) {
                    return Err(format!(
                        "sort requires a List of Text, Int or Float64 at instruction {pc}"
                    ));
                }
                state.stack.push(Type::List(item));
            }
            Op::SortByKey(target) => {
                let key_function = artifact.functions.get(*target).ok_or_else(|| {
                    format!("sort_by references missing key function at instruction {pc}")
                })?;
                if key_function.parameters.len() != 1 || !is_sort_key_type(&key_function.result) {
                    return Err(format!(
                        "sort_by key function must have type (T) -> K with K in Text, Int, Float64 at instruction {pc}"
                    ));
                }
                let Type::List(item) = pop_type(&mut state.stack, pc)? else {
                    return Err(format!("sort_by input must be a List at instruction {pc}"));
                };
                if *item != key_function.parameters[0] {
                    return Err(format!(
                        "sort_by key function parameter type differs from list item at instruction {pc}"
                    ));
                }
                state.stack.push(Type::List(item));
            }
            Op::SortByIntKey(target) => {
                let key_function = artifact.functions.get(*target).ok_or_else(|| {
                    format!("sort_by_int_key references missing key function at instruction {pc}")
                })?;
                if key_function.parameters.len() != 1 || key_function.result != Type::Int {
                    return Err(format!(
                        "sort_by_int_key key function must have type (T) -> Int at instruction {pc}"
                    ));
                }
                let Type::List(item) = pop_type(&mut state.stack, pc)? else {
                    return Err(format!(
                        "sort_by_int_key input must be a List at instruction {pc}"
                    ));
                };
                if *item != key_function.parameters[0] {
                    return Err(format!(
                        "sort_by_int_key key function parameter type differs from list item at instruction {pc}"
                    ));
                }
                state.stack.push(Type::List(item));
            }
            Op::MergeSortedByIntKey(target) => {
                let key_function = artifact.functions.get(*target).ok_or_else(|| {
                    format!("merge_sorted_by_int_key references missing key function at instruction {pc}")
                })?;
                if key_function.parameters.len() != 1 || key_function.result != Type::Int {
                    return Err(format!(
                        "merge_sorted_by_int_key key function must have type (T) -> Int at instruction {pc}"
                    ));
                }
                let Type::List(feed_item) = pop_type(&mut state.stack, pc)? else {
                    return Err(format!(
                        "merge_sorted_by_int_key input must be a List of Lists at instruction {pc}"
                    ));
                };
                let Type::List(item) = *feed_item else {
                    return Err(format!(
                        "merge_sorted_by_int_key input must be a List of Lists at instruction {pc}"
                    ));
                };
                if *item != key_function.parameters[0] {
                    return Err(format!(
                        "merge_sorted_by_int_key key function parameter type differs from feed item at instruction {pc}"
                    ));
                }
                state.stack.push(Type::List(item));
            }
            Op::TextCaseFold | Op::TextCollapseWhitespace => {
                if pop_type(&mut state.stack, pc)? != Type::Text {
                    return Err(format!(
                        "Unicode text operation requires Text at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Text);
            }
            Op::TextNormalize => {
                if pop_type(&mut state.stack, pc)? != Type::Text
                    || pop_type(&mut state.stack, pc)? != Type::Text
                {
                    return Err(format!(
                        "text_normalize requires Text value and form at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Result(
                    Box::new(Type::Text),
                    Box::new(Type::Record("StdError".into())),
                ));
            }
            Op::TextLower | Op::TextUpper => {
                if pop_type(&mut state.stack, pc)? != Type::Text {
                    return Err(format!(
                        "text_lower and text_upper require Text at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Text);
            }
            Op::IntToTextRadix => {
                if pop_type(&mut state.stack, pc)? != Type::Int
                    || pop_type(&mut state.stack, pc)? != Type::Int
                {
                    return Err(format!(
                        "int_to_text_radix requires Int and Int at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Text);
            }
            Op::TextParseIntRadix => {
                if pop_type(&mut state.stack, pc)? != Type::Int
                    || pop_type(&mut state.stack, pc)? != Type::Text
                {
                    return Err(format!(
                        "text_parse_int_radix requires Text and Int at instruction {pc}"
                    ));
                }
                state
                    .stack
                    .push(Type::Result(Box::new(Type::Int), Box::new(Type::FileError)));
            }
            Op::JsonKeys => {
                if pop_type(&mut state.stack, pc)? != Type::Json {
                    return Err(format!("json_keys requires Json at instruction {pc}"));
                }
                state.stack.push(Type::Result(
                    Box::new(Type::List(Box::new(Type::Text))),
                    Box::new(Type::JsonError),
                ));
            }
            Op::JsonKeysInOrder => {
                if pop_type(&mut state.stack, pc)? != Type::Text {
                    return Err(format!(
                        "json_keys_in_order requires Text at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Result(
                    Box::new(Type::List(Box::new(Type::Text))),
                    Box::new(Type::JsonError),
                ));
            }
            Op::JsonStringifyPretty => {
                if pop_type(&mut state.stack, pc)? != Type::Int
                    || pop_type(&mut state.stack, pc)? != Type::Json
                {
                    return Err(format!(
                        "json_stringify_pretty requires Json and Int at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Text);
            }
            Op::JsonStringifyWith => {
                // (Json, indented: Bool, indent: Int, ascii_only: Bool, sort_keys: Bool,
                // item_separator: Text, key_separator: Text) -> Text
                for want in [
                    Type::Text,
                    Type::Text,
                    Type::Bool,
                    Type::Bool,
                    Type::Int,
                    Type::Bool,
                    Type::Json,
                ] {
                    if pop_type(&mut state.stack, pc)? != want {
                        return Err(format!(
                            "json_stringify_with has the wrong operand types at instruction {pc}"
                        ));
                    }
                }
                state.stack.push(Type::Text);
            }
            Op::JsonKeysOrdered => {
                if pop_type(&mut state.stack, pc)? != Type::Json {
                    return Err(format!(
                        "json_keys_ordered requires Json at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Result(
                    Box::new(Type::List(Box::new(Type::Text))),
                    Box::new(Type::JsonError),
                ));
            }
            Op::JsonReformat => {
                // (Text, indented: Bool, indent: Int, ascii_only: Bool, sort_keys: Bool,
                // item_separator: Text, key_separator: Text) -> Result[Text, JsonError]
                for want in [
                    Type::Text,
                    Type::Text,
                    Type::Bool,
                    Type::Bool,
                    Type::Int,
                    Type::Bool,
                    Type::Text,
                ] {
                    if pop_type(&mut state.stack, pc)? != want {
                        return Err(format!(
                            "json_reformat has the wrong operand types at instruction {pc}"
                        ));
                    }
                }
                state.stack.push(Type::Result(
                    Box::new(Type::Text),
                    Box::new(Type::JsonError),
                ));
            }
            Op::Sleep => {
                if pop_type(&mut state.stack, pc)? != Type::Int {
                    return Err(format!(
                        "sleep_ms requires an Int count at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Unit);
            }
            Op::RandomBytes => {
                if pop_type(&mut state.stack, pc)? != Type::Int {
                    return Err(format!(
                        "crypto_random_bytes requires an Int count at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Result(
                    Box::new(Type::Bytes),
                    Box::new(Type::Record("StdError".into())),
                ));
            }
            Op::CryptoHmacSha256 => {
                if pop_type(&mut state.stack, pc)? != Type::Bytes
                    || pop_type(&mut state.stack, pc)? != Type::Bytes
                {
                    return Err(format!(
                        "crypto_hmac_sha256 requires key and body Bytes at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Bytes);
            }
            Op::CryptoVerifyHmacSha256 => {
                if pop_type(&mut state.stack, pc)? != Type::Bytes
                    || pop_type(&mut state.stack, pc)? != Type::Bytes
                    || pop_type(&mut state.stack, pc)? != Type::Bytes
                {
                    return Err(format!(
                        "crypto_verify_hmac_sha256 requires three Bytes values at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Bool);
            }
            Op::SqliteOpen => {
                if pop_type(&mut state.stack, pc)? != Type::Text {
                    return Err(format!(
                        "sqlite_open requires Text path at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Result(
                    Box::new(Type::NativeResource("Db".into())),
                    Box::new(Type::Record("StdError".into())),
                ));
            }
            Op::SqliteBegin | Op::SqliteBeginRead => {
                if pop_type(&mut state.stack, pc)? != Type::NativeResource("Db".into()) {
                    return Err(format!("sqlite_begin requires Db at instruction {pc}"));
                }
                state.stack.push(Type::Result(
                    Box::new(Type::NativeResource("Transaction".into())),
                    Box::new(Type::Record("StdError".into())),
                ));
            }
            Op::LogAppend => {
                if pop_type(&mut state.stack, pc)? != Type::Text
                    || pop_type(&mut state.stack, pc)? != Type::Text
                {
                    return Err(format!(
                        "log append requires Text path and line at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Result(
                    Box::new(Type::Unit),
                    Box::new(Type::FileError),
                ));
            }
            Op::LogDefaultLevel => state.stack.push(Type::Text),
            Op::StdinReadLine => {
                state.stack.push(Type::Result(
                    Box::new(Type::Option(Box::new(Type::Text))),
                    Box::new(Type::Record("StdError".into())),
                ));
            }
            Op::StdinReadAll => {
                state.stack.push(Type::Result(
                    Box::new(Type::Bytes),
                    Box::new(Type::Record("StdError".into())),
                ));
            }
            Op::GzipCompress | Op::ZlibCompress => {
                if pop_type(&mut state.stack, pc)? != Type::Bytes {
                    return Err(format!(
                        "compression requires Bytes input at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Bytes);
            }
            Op::GzipDecompress | Op::ZlibDecompress => {
                if pop_type(&mut state.stack, pc)? != Type::Int
                    || pop_type(&mut state.stack, pc)? != Type::Bytes
                {
                    return Err(format!(
                        "decompression requires Bytes input and an Int output ceiling at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Result(
                    Box::new(Type::Bytes),
                    Box::new(Type::Record("StdError".into())),
                ));
            }
            Op::ZstdCompress | Op::SnappyCompress | Op::Lz4Compress => {
                if pop_type(&mut state.stack, pc)? != Type::Bytes {
                    return Err(format!(
                        "compression requires Bytes input at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Bytes);
            }
            Op::ZstdDecompress | Op::SnappyDecompress | Op::Lz4Decompress => {
                if pop_type(&mut state.stack, pc)? != Type::Int
                    || pop_type(&mut state.stack, pc)? != Type::Bytes
                {
                    return Err(format!(
                        "decompression requires Bytes input and an Int output ceiling at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Result(
                    Box::new(Type::Bytes),
                    Box::new(Type::Record("StdError".into())),
                ));
            }
            Op::ParquetSchema => {
                if pop_type(&mut state.stack, pc)? != Type::Text {
                    return Err(format!(
                        "parquet_schema requires a Text path at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Result(
                    Box::new(Type::List(Box::new(Type::Record("ParquetField".into())))),
                    Box::new(Type::FileError),
                ));
            }
            Op::ParquetRows => {
                if pop_type(&mut state.stack, pc)? != Type::Text {
                    return Err(format!(
                        "parquet_rows requires a Text path at instruction {pc}"
                    ));
                }
                state
                    .stack
                    .push(Type::Result(Box::new(Type::Int), Box::new(Type::FileError)));
            }
            Op::ParquetReadColumns | Op::ParquetReadColumnsBytes => {
                let source = if matches!(instruction.op, Op::ParquetReadColumns) {
                    Type::Text
                } else {
                    Type::Bytes
                };
                if pop_type(&mut state.stack, pc)? != Type::List(Box::new(Type::Text))
                    || pop_type(&mut state.stack, pc)? != source
                {
                    return Err(format!(
                        "parquet reads require a source and a List[Text] of columns at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Result(
                    Box::new(Type::List(Box::new(Type::Record("ParquetColumn".into())))),
                    Box::new(Type::FileError),
                ));
            }
            Op::ParquetWriteColumns => {
                if pop_type(&mut state.stack, pc)? != Type::Text
                    || pop_type(&mut state.stack, pc)?
                        != Type::List(Box::new(Type::Record("ParquetColumn".into())))
                    || pop_type(&mut state.stack, pc)? != Type::Text
                {
                    return Err(format!(
                        "parquet_write_columns requires a Text path, a List[ParquetColumn] and a Text codec at instruction {pc}"
                    ));
                }
                state
                    .stack
                    .push(Type::Result(Box::new(Type::Int), Box::new(Type::FileError)));
            }
            Op::YamlParse => {
                if pop_type(&mut state.stack, pc)? != Type::Text {
                    return Err(format!("yaml_parse requires Text at instruction {pc}"));
                }
                state.stack.push(Type::Result(
                    Box::new(Type::Json),
                    Box::new(Type::Record("StdError".into())),
                ));
            }
            Op::SqliteExecute | Op::SqliteQuery => {
                if pop_type(&mut state.stack, pc)?
                    != Type::List(Box::new(Type::Record("SqlValue".into())))
                    || pop_type(&mut state.stack, pc)? != Type::Text
                    || pop_type(&mut state.stack, pc)? != Type::NativeResource("Transaction".into())
                {
                    return Err(format!(
                        "SQLite execution requires Transaction, Text SQL, and List[SqlValue] at instruction {pc}"
                    ));
                }
                let result = if instruction.op == Op::SqliteExecute {
                    Type::Int
                } else {
                    Type::List(Box::new(Type::Record("SqlRow".into())))
                };
                state.stack.push(Type::Result(
                    Box::new(result),
                    Box::new(Type::Record("StdError".into())),
                ));
            }
            Op::SqliteCommit | Op::SqliteRollback => {
                if pop_type(&mut state.stack, pc)? != Type::NativeResource("Transaction".into()) {
                    return Err(format!(
                        "SQLite transaction finalizer requires Transaction at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Result(
                    Box::new(Type::Unit),
                    Box::new(Type::Record("StdError".into())),
                ));
            }
            Op::SqliteClose => {
                if pop_type(&mut state.stack, pc)? != Type::NativeResource("Db".into()) {
                    return Err(format!("sqlite_close requires Db at instruction {pc}"));
                }
                state.stack.push(Type::Result(
                    Box::new(Type::Unit),
                    Box::new(Type::Record("StdError".into())),
                ));
            }
            Op::TomlParse => {
                if pop_type(&mut state.stack, pc)? != Type::Text {
                    return Err(format!("toml_parse requires Text at instruction {pc}"));
                }
                state.stack.push(Type::Result(
                    Box::new(Type::NativeResource("TomlDocument".into())),
                    Box::new(Type::Record("StdError".into())),
                ));
            }
            Op::TomlGetTextList | Op::TomlKeys => {
                if pop_type(&mut state.stack, pc)? != Type::List(Box::new(Type::Text))
                    || pop_type(&mut state.stack, pc)?
                        != Type::NativeResource("TomlDocument".into())
                {
                    return Err(format!(
                        "TOML lookup requires TomlDocument and List[Text] path at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Result(
                    Box::new(Type::List(Box::new(Type::Text))),
                    Box::new(Type::Record("StdError".into())),
                ));
            }
            Op::TomlHas | Op::TomlGetText | Op::TomlGetInt | Op::TomlGetBool => {
                if pop_type(&mut state.stack, pc)? != Type::List(Box::new(Type::Text))
                    || pop_type(&mut state.stack, pc)?
                        != Type::NativeResource("TomlDocument".into())
                {
                    return Err(format!(
                        "TOML lookup requires TomlDocument and List[Text] path at instruction {pc}"
                    ));
                }
                if instruction.op == Op::TomlHas {
                    state.stack.push(Type::Bool);
                } else {
                    let result = match instruction.op {
                        Op::TomlGetText => Type::Text,
                        Op::TomlGetInt => Type::Int,
                        Op::TomlGetBool => Type::Bool,
                        _ => unreachable!(),
                    };
                    state.stack.push(Type::Result(
                        Box::new(result),
                        Box::new(Type::Record("StdError".into())),
                    ));
                }
            }
            Op::TomlPutText | Op::TomlPutInt | Op::TomlPutBool => {
                let value_type = match instruction.op {
                    Op::TomlPutText => Type::Text,
                    Op::TomlPutInt => Type::Int,
                    Op::TomlPutBool => Type::Bool,
                    _ => unreachable!(),
                };
                if pop_type(&mut state.stack, pc)? != value_type
                    || pop_type(&mut state.stack, pc)? != Type::List(Box::new(Type::Text))
                    || pop_type(&mut state.stack, pc)?
                        != Type::NativeResource("TomlDocument".into())
                {
                    return Err(format!(
                        "TOML edit requires matching document, path, and value types at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Result(
                    Box::new(Type::Unit),
                    Box::new(Type::Record("StdError".into())),
                ));
            }
            Op::TomlParseWith => {
                if pop_type(&mut state.stack, pc)? != Type::Text
                    || pop_type(&mut state.stack, pc)? != Type::Text
                {
                    return Err(format!(
                        "toml_parse_with requires Text source and Text version at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Result(
                    Box::new(Type::NativeResource("TomlDocument".into())),
                    Box::new(Type::Record("StdError".into())),
                ));
            }
            Op::TomlFromJson => {
                if pop_type(&mut state.stack, pc)? != Type::Bool
                    || pop_type(&mut state.stack, pc)? != Type::Json
                {
                    return Err(format!(
                        "toml_from_json requires Json and Bool at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Result(
                    Box::new(Type::NativeResource("TomlDocument".into())),
                    Box::new(Type::Record("StdError".into())),
                ));
            }
            Op::TomlVersion => {
                if pop_type(&mut state.stack, pc)? != Type::NativeResource("TomlDocument".into()) {
                    return Err(format!(
                        "toml_version requires TomlDocument at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Text);
            }
            Op::TomlGetJson
            | Op::TomlRemove
            | Op::TomlKind
            | Op::TomlGetFloat
            | Op::TomlGetDatetime
            | Op::TomlGetInstant
            | Op::TomlLen => {
                let extra = instruction.op == Op::TomlGetJson;
                if extra && pop_type(&mut state.stack, pc)? != Type::Bool {
                    return Err(format!(
                        "toml_get_json requires a Bool for the tagged form at instruction {pc}"
                    ));
                }
                if pop_type(&mut state.stack, pc)? != Type::List(Box::new(Type::Text))
                    || pop_type(&mut state.stack, pc)?
                        != Type::NativeResource("TomlDocument".into())
                {
                    return Err(format!(
                        "TOML lookup requires TomlDocument and List[Text] path at instruction {pc}"
                    ));
                }
                let result = match instruction.op {
                    Op::TomlGetJson => Type::Json,
                    Op::TomlRemove => Type::Bool,
                    Op::TomlKind | Op::TomlGetDatetime => Type::Text,
                    Op::TomlGetFloat => Type::Float64,
                    _ => Type::Int,
                };
                state.stack.push(Type::Result(
                    Box::new(result),
                    Box::new(Type::Record("StdError".into())),
                ));
            }
            Op::TomlPutJson | Op::TomlPutFloat | Op::TomlPutDatetime => {
                if instruction.op == Op::TomlPutJson
                    && (pop_type(&mut state.stack, pc)? != Type::Bool
                        || pop_type(&mut state.stack, pc)? != Type::Bool)
                {
                    return Err(format!(
                        "toml_put_json requires Bool flags for the tagged and inline forms at instruction {pc}"
                    ));
                }
                let value_type = match instruction.op {
                    Op::TomlPutJson => Type::Json,
                    Op::TomlPutFloat => Type::Float64,
                    _ => Type::Text,
                };
                if pop_type(&mut state.stack, pc)? != value_type
                    || pop_type(&mut state.stack, pc)? != Type::List(Box::new(Type::Text))
                    || pop_type(&mut state.stack, pc)?
                        != Type::NativeResource("TomlDocument".into())
                {
                    return Err(format!(
                        "TOML edit requires matching document, path, and value types at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Result(
                    Box::new(Type::Unit),
                    Box::new(Type::Record("StdError".into())),
                ));
            }
            Op::UnicodeCase => {
                if pop_type(&mut state.stack, pc)? != Type::Text
                    || pop_type(&mut state.stack, pc)? != Type::Text
                    || pop_type(&mut state.stack, pc)? != Type::Text
                {
                    return Err(format!(
                        "unicode_case requires three Text operands at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Text);
            }
            Op::UnicodeCompare => {
                if pop_type(&mut state.stack, pc)? != Type::Text
                    || pop_type(&mut state.stack, pc)? != Type::Text
                    || pop_type(&mut state.stack, pc)? != Type::Text
                {
                    return Err(format!(
                        "unicode_compare requires three Text operands at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Result(
                    Box::new(Type::Int),
                    Box::new(Type::Record("StdError".into())),
                ));
            }
            Op::UnicodeIsNormalized | Op::UnicodeSegments | Op::UnicodeSortKey => {
                if pop_type(&mut state.stack, pc)? != Type::Text
                    || pop_type(&mut state.stack, pc)? != Type::Text
                {
                    return Err(format!("unicode_is_normalized, unicode_segments and unicode_sort_key require two Text operands at instruction {pc}"));
                }
                match instruction.op {
                    Op::UnicodeIsNormalized => {
                        state.stack.push(Type::Result(
                            Box::new(Type::Bool),
                            Box::new(Type::Record("StdError".into())),
                        ));
                    }
                    Op::UnicodeSegments => {
                        state.stack.push(Type::Result(
                            Box::new(Type::List(Box::new(Type::Text))),
                            Box::new(Type::Record("StdError".into())),
                        ));
                    }
                    _ => {
                        state.stack.push(Type::Result(
                            Box::new(Type::Bytes),
                            Box::new(Type::Record("StdError".into())),
                        ));
                    }
                }
            }
            Op::UnicodeBidiLevels | Op::UnicodeBidiReorder => {
                if pop_type(&mut state.stack, pc)? != Type::Text
                    || pop_type(&mut state.stack, pc)? != Type::Text
                {
                    return Err(format!(
                        "the bidirectional functions require two Text at instruction {pc}"
                    ));
                }
                let value = if instruction.op == Op::UnicodeBidiReorder {
                    Type::Text
                } else {
                    Type::List(Box::new(Type::Int))
                };
                state.stack.push(Type::Result(
                    Box::new(value),
                    Box::new(Type::Record("StdError".into())),
                ));
            }
            Op::UnicodeWidth => {
                if pop_type(&mut state.stack, pc)? != Type::Text {
                    return Err(format!("unicode_width requires Text at instruction {pc}"));
                }
                state.stack.push(Type::Int);
            }
            Op::UnicodeProperty | Op::UnicodeFlag => {
                if pop_type(&mut state.stack, pc)? != Type::Text
                    || pop_type(&mut state.stack, pc)? != Type::Int
                {
                    return Err(format!("unicode_property and unicode_flag require an Int and a Text at instruction {pc}"));
                }
                if instruction.op == Op::UnicodeProperty {
                    state.stack.push(Type::Result(
                        Box::new(Type::Text),
                        Box::new(Type::Record("StdError".into())),
                    ));
                } else {
                    state.stack.push(Type::Result(
                        Box::new(Type::Bool),
                        Box::new(Type::Record("StdError".into())),
                    ));
                }
            }
            Op::UnicodeLookup => {
                if pop_type(&mut state.stack, pc)? != Type::Text {
                    return Err(format!("unicode_lookup requires Text at instruction {pc}"));
                }
                state.stack.push(Type::Result(
                    Box::new(Type::Text),
                    Box::new(Type::Record("StdError".into())),
                ));
            }
            Op::UnicodeCaselessEq => {
                if pop_type(&mut state.stack, pc)? != Type::Bool
                    || pop_type(&mut state.stack, pc)? != Type::Text
                    || pop_type(&mut state.stack, pc)? != Type::Text
                {
                    return Err(format!(
                        "unicode_caseless_eq requires two Text and a Bool at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Bool);
            }
            Op::UnicodeVersion => state.stack.push(Type::Text),
            Op::UnicodeLocales => state.stack.push(Type::List(Box::new(Type::Text))),
            Op::TomlRender => {
                if pop_type(&mut state.stack, pc)? != Type::NativeResource("TomlDocument".into()) {
                    return Err(format!(
                        "toml_render requires TomlDocument at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Text);
            }
            Op::CalendarParse => {
                if pop_type(&mut state.stack, pc)? != Type::Text {
                    return Err(format!("calendar_parse requires Text at instruction {pc}"));
                }
                state.stack.push(Type::Result(
                    Box::new(Type::List(Box::new(Type::Record("CalendarEvent".into())))),
                    Box::new(Type::Record("StdError".into())),
                ));
            }
            Op::ReadText => {
                if pop_type(&mut state.stack, pc)? != Type::Text {
                    return Err(format!("read_text path must be Text at instruction {pc}"));
                }
                state.stack.push(Type::Result(
                    Box::new(Type::Text),
                    Box::new(Type::FileError),
                ));
            }
            Op::HttpGet => {
                if pop_type(&mut state.stack, pc)? != Type::Text {
                    return Err(format!("http_get URL must be Text at instruction {pc}"));
                }
                state.stack.push(Type::Result(
                    Box::new(Type::Text),
                    Box::new(Type::HttpError),
                ));
            }
            Op::HttpRequest => {
                if pop_type(&mut state.stack, pc)? != Type::Text
                    || pop_type(&mut state.stack, pc)? != Type::Map(Box::new(Type::Text))
                    || pop_type(&mut state.stack, pc)? != Type::Text
                    || pop_type(&mut state.stack, pc)? != Type::Text
                {
                    return Err(format!(
                        "http_request requires Text method and URL, Map[Text] headers, and Text body at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Result(
                    Box::new(Type::Json),
                    Box::new(Type::HttpError),
                ));
            }
            Op::HttpRequestWithTimeout => {
                if pop_type(&mut state.stack, pc)? != Type::Int
                    || pop_type(&mut state.stack, pc)? != Type::Text
                    || pop_type(&mut state.stack, pc)? != Type::Map(Box::new(Type::Text))
                    || pop_type(&mut state.stack, pc)? != Type::Text
                    || pop_type(&mut state.stack, pc)? != Type::Text
                {
                    return Err(format!(
                        "http_request_with_timeout requires Text method and URL, Map[Text] headers, Text body, and Int timeout_ms at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Result(
                    Box::new(Type::Json),
                    Box::new(Type::HttpError),
                ));
            }
            Op::HttpRequestBytes => {
                if pop_type(&mut state.stack, pc)? != Type::Int
                    || pop_type(&mut state.stack, pc)? != Type::Bytes
                    || pop_type(&mut state.stack, pc)? != Type::Map(Box::new(Type::Text))
                    || pop_type(&mut state.stack, pc)? != Type::Text
                    || pop_type(&mut state.stack, pc)? != Type::Text
                {
                    return Err(format!(
                        "http_request_bytes requires Text method and URL, Map[Text] headers, Bytes body, and Int timeout_ms at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Result(
                    Box::new(Type::Record("HttpResponse".into())),
                    Box::new(Type::HttpError),
                ));
            }
            Op::HttpResponseText => {
                if pop_type(&mut state.stack, pc)? != Type::Record("HttpResponse".into()) {
                    return Err(format!(
                        "http_response_text requires HttpResponse at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Result(
                    Box::new(Type::Text),
                    Box::new(Type::HttpError),
                ));
            }
            Op::HttpResponseJson => {
                if pop_type(&mut state.stack, pc)? != Type::Record("HttpResponse".into()) {
                    return Err(format!(
                        "http_response_json_bytes requires HttpResponse at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Result(
                    Box::new(Type::Json),
                    Box::new(Type::Record("StdError".into())),
                ));
            }
            Op::WriteText => {
                if pop_type(&mut state.stack, pc)? != Type::Text
                    || pop_type(&mut state.stack, pc)? != Type::Text
                {
                    return Err(format!(
                        "write_text requires Text path and content at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Result(
                    Box::new(Type::Unit),
                    Box::new(Type::FileError),
                ));
            }
            Op::WriteTextAtomic => {
                if pop_type(&mut state.stack, pc)? != Type::Text
                    || pop_type(&mut state.stack, pc)? != Type::Text
                {
                    return Err(format!(
                        "write_text_atomic requires Text path and content at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Result(
                    Box::new(Type::Unit),
                    Box::new(Type::FileError),
                ));
            }
            Op::ReadBytes => {
                if pop_type(&mut state.stack, pc)? != Type::Text {
                    return Err(format!("read_bytes path must be Text at instruction {pc}"));
                }
                state.stack.push(Type::Result(
                    Box::new(Type::Bytes),
                    Box::new(Type::FileError),
                ));
            }
            Op::FileOpenLines | Op::CsvOpen => {
                if pop_type(&mut state.stack, pc)? != Type::Text {
                    return Err(format!("file reader path must be Text at instruction {pc}"));
                }
                state.stack.push(Type::Result(
                    Box::new(Type::NativeResource("FileReader".into())),
                    Box::new(Type::FileError),
                ));
            }
            Op::FileNextLine | Op::CsvNext | Op::FileClose => {
                if pop_type(&mut state.stack, pc)? != Type::NativeResource("FileReader".into()) {
                    return Err(format!(
                        "file reader operation requires FileReader at instruction {pc}"
                    ));
                }
                let result = match instruction.op {
                    Op::FileNextLine => Type::Option(Box::new(Type::Record("SourceLine".into()))),
                    Op::CsvNext => Type::Option(Box::new(Type::Record("CsvRow".into()))),
                    Op::FileClose => Type::Unit,
                    _ => unreachable!(),
                };
                state
                    .stack
                    .push(Type::Result(Box::new(result), Box::new(Type::FileError)));
            }
            Op::FileOpenWriter => {
                if pop_type(&mut state.stack, pc)? != Type::Text {
                    return Err(format!("file writer path must be Text at instruction {pc}"));
                }
                state.stack.push(Type::Result(
                    Box::new(Type::NativeResource("FileWriter".into())),
                    Box::new(Type::FileError),
                ));
            }
            Op::FileWrite => {
                if pop_type(&mut state.stack, pc)? != Type::Text
                    || pop_type(&mut state.stack, pc)? != Type::NativeResource("FileWriter".into())
                {
                    return Err(format!(
                        "file_write requires a FileWriter and Text at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Result(
                    Box::new(Type::Unit),
                    Box::new(Type::FileError),
                ));
            }
            Op::FileCloseWriter => {
                if pop_type(&mut state.stack, pc)? != Type::NativeResource("FileWriter".into()) {
                    return Err(format!(
                        "file_close_writer requires a FileWriter at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Result(
                    Box::new(Type::Unit),
                    Box::new(Type::FileError),
                ));
            }
            Op::CsvReadColumns => {
                if pop_type(&mut state.stack, pc)? != Type::Map(Box::new(Type::Text))
                    || pop_type(&mut state.stack, pc)? != Type::Text
                {
                    return Err(format!(
                        "csv_read_columns requires a Text path and Map[Text, Text] kinds at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Result(
                    Box::new(Type::List(Box::new(Type::Record("CsvColumn".into())))),
                    Box::new(Type::FileError),
                ));
            }
            Op::CsvEncode => {
                if pop_type(&mut state.stack, pc)?
                    != Type::List(Box::new(Type::List(Box::new(Type::Text))))
                {
                    return Err(format!(
                        "csv_encode requires List[List[Text]] at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Result(
                    Box::new(Type::Text),
                    Box::new(Type::FileError),
                ));
            }
            Op::TimeParseDate | Op::TimeParseTimestamp | Op::SemVerParse => {
                if pop_type(&mut state.stack, pc)? != Type::Text {
                    return Err(format!("data parser requires Text at instruction {pc}"));
                }
                let record = match instruction.op {
                    Op::TimeParseDate => "Date",
                    Op::TimeParseTimestamp => "Instant",
                    Op::SemVerParse => "SemVer",
                    _ => unreachable!(),
                };
                state.stack.push(Type::Result(
                    Box::new(Type::Record(record.into())),
                    Box::new(Type::FileError),
                ));
            }
            Op::TimeFormatUtc => {
                if pop_type(&mut state.stack, pc)? != Type::Record("Instant".into()) {
                    return Err(format!(
                        "time_format_utc requires Instant at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Text);
            }
            Op::TimeFormatUtcDate => {
                if pop_type(&mut state.stack, pc)? != Type::Record("Instant".into()) {
                    return Err(format!(
                        "time_format_utc_date requires Instant at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Text);
            }
            Op::UnixTimeMs => state.stack.push(Type::Int),
            Op::TimeTodayLocal => state.stack.push(Type::Record("Date".into())),
            Op::TimeResolveLocal => {
                if pop_type(&mut state.stack, pc)? != Type::Text
                    || pop_type(&mut state.stack, pc)? != Type::Record("LocalDateTime".into())
                {
                    return Err(format!(
                        "resolve_local requires LocalDateTime and Text at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Result(
                    Box::new(Type::Record("TemporalResolution".into())),
                    Box::new(Type::Record("TimeError".into())),
                ));
            }
            Op::TimeZoneDataVersion => state.stack.push(Type::Text),
            Op::SemVerCompare => {
                if pop_type(&mut state.stack, pc)? != Type::Record("SemVer".into())
                    || pop_type(&mut state.stack, pc)? != Type::Record("SemVer".into())
                {
                    return Err(format!(
                        "semver_compare requires two SemVer records at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Int);
            }
            Op::CliParse => {
                if pop_type(&mut state.stack, pc)?
                    != Type::List(Box::new(Type::Record("CliOption".into())))
                    || pop_type(&mut state.stack, pc)? != Type::List(Box::new(Type::Text))
                {
                    return Err(format!(
                        "cli_parse requires List[Text] and List[CliOption] at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Result(
                    Box::new(Type::Record("CliArgs".into())),
                    Box::new(Type::FileError),
                ));
            }
            Op::FsWalk => {
                if pop_type(&mut state.stack, pc)? != Type::Text {
                    return Err(format!("fs_walk requires Text at instruction {pc}"));
                }
                state.stack.push(Type::Result(
                    Box::new(Type::List(Box::new(Type::Record("DirectoryEntry".into())))),
                    Box::new(Type::FileError),
                ));
            }
            Op::ListGetOption => {
                if pop_type(&mut state.stack, pc)? != Type::Int {
                    return Err(format!("list_get index must be Int at instruction {pc}"));
                }
                let Type::List(item) = pop_type(&mut state.stack, pc)? else {
                    return Err(format!("list_get requires List at instruction {pc}"));
                };
                state.stack.push(Type::Option(item));
            }
            Op::MapGetOption => {
                if pop_type(&mut state.stack, pc)? != Type::Text {
                    return Err(format!("map_get key must be Text at instruction {pc}"));
                }
                let Type::Map(item) = pop_type(&mut state.stack, pc)? else {
                    return Err(format!("map_get requires Map at instruction {pc}"));
                };
                state.stack.push(Type::Option(item));
            }
            Op::TextParseInt | Op::TextParseFloat => {
                if pop_type(&mut state.stack, pc)? != Type::Text {
                    return Err(format!(
                        "text numeric parser requires Text at instruction {pc}"
                    ));
                }
                let parsed = if instruction.op == Op::TextParseInt {
                    Type::Int
                } else {
                    Type::Float64
                };
                state
                    .stack
                    .push(Type::Result(Box::new(parsed), Box::new(Type::FileError)));
            }
            Op::WriteBytes => {
                if pop_type(&mut state.stack, pc)? != Type::Bytes
                    || pop_type(&mut state.stack, pc)? != Type::Text
                {
                    return Err(format!(
                        "write_bytes requires Text path and Bytes content at instruction {pc}"
                    ));
                }
                state.stack.push(Type::Result(
                    Box::new(Type::Unit),
                    Box::new(Type::FileError),
                ));
            }
            Op::Args => state.stack.push(Type::List(Box::new(Type::Text))),
            Op::ArgsFrom => {
                if pop_type(&mut state.stack, pc)? != Type::Int {
                    return Err(format!("args_from requires Int at instruction {pc}"));
                }
                state.stack.push(Type::List(Box::new(Type::Text)));
            }
            Op::Environment => {
                if pop_type(&mut state.stack, pc)? != Type::Text {
                    return Err(format!("env name must be Text at instruction {pc}"));
                }
                state.stack.push(Type::Option(Box::new(Type::Text)));
            }
            Op::Jump(target) => successors.push(*target),
            Op::JumpIfFalse(target) => {
                if pop_type(&mut state.stack, pc)? != Type::Bool {
                    return Err(format!(
                        "conditional jump requires Bool at instruction {pc}"
                    ));
                }
                successors.push(*target);
                successors.push(pc + 1);
            }
            Op::Return => {
                let result = pop_type(&mut state.stack, pc)?;
                if result != function.result || !state.stack.is_empty() {
                    return Err(format!(
                        "return type or stack height is invalid at instruction {pc}: expected {:?}, got {:?}, stack {:?}",
                        function.result, result, state.stack
                    ));
                }
                has_return = true;
            }
        }
        if let Some(shapes) = shapes.as_deref_mut() {
            let (pops, pops_function, pops_result) = POPPED.with(std::cell::Cell::get);
            let pushes = (state.stack.len() + pops).saturating_sub(height);
            let top = |stack: &SharedStack<Type>, count: usize| {
                let mut types: Vec<Type> = stack.from_top().take(count).cloned().collect();
                types.reverse();
                types
            };
            shapes[pc] = Some(StackShape {
                pops,
                pushes,
                pops_function,
                pops_result,
                operands: states[pc]
                    .as_ref()
                    .map(|before| top(&before.stack, pops))
                    .unwrap_or_default(),
                results: top(&state.stack, pushes),
            });
        }
        if !matches!(
            instruction.op,
            Op::Jump(_) | Op::JumpIfFalse(_) | Op::Return
        ) {
            successors.push(pc + 1);
        }
        for next in successors {
            if next >= function.code.len() {
                return Err(format!(
                    "control flow falls off the end at instruction {pc}"
                ));
            }
            match &mut states[next] {
                None => {
                    states[next] = Some(state.clone());
                    pending.push(next);
                }
                Some(previous) => {
                    if previous.stack != state.stack {
                        return Err(format!("inconsistent stack types at instruction {next}"));
                    }
                    if previous.locals.join(&state.locals, &forget_on_difference) {
                        pending.push(next);
                    }
                }
            }
        }
    }
    if !has_return {
        return Err("no reachable return".into());
    }
    Ok(())
}

/// Whether `ty` is one the browser ABI can carry across a host call: `Int`, `Float64`, `Bool`,
/// `Text`, `Bytes`, `Unit`, `List`, `Map`, records, `Option`, `Result` and `Json`.
fn host_wire_type(
    ty: &Type,
    records: &[guion_model::RecordDefinition],
    seen: &mut Vec<String>,
) -> bool {
    match ty {
        Type::Int
        | Type::Float64
        | Type::Bool
        | Type::Text
        | Type::Bytes
        | Type::Unit
        | Type::Json => true,
        Type::List(item) | Type::Map(item) | Type::Option(item) => {
            host_wire_type(item, records, seen)
        }
        Type::Result(ok, err) => {
            host_wire_type(ok, records, seen) && host_wire_type(err, records, seen)
        }
        Type::Record(name) => {
            if seen.iter().any(|known| known == name) {
                return true;
            }
            seen.push(name.clone());
            let ok = records
                .iter()
                .find(|record| record.name == *name)
                .is_none_or(|record| {
                    record
                        .fields
                        .iter()
                        .all(|field| host_wire_type(&field.ty, records, seen))
                });
            seen.pop();
            ok
        }
        Type::RecordApp(_, arguments) => arguments
            .iter()
            .all(|argument| host_wire_type(argument, records, seen)),
        _ => false,
    }
}

/// Operand types of a bzip2 function, in push order.
fn bzip2_operand_types(function: guion_model::Bzip2Function) -> Vec<Type> {
    use guion_model::Bzip2Function as B;
    match function {
        B::Compress => vec![Type::Bytes],
        B::Decompress | B::CompressLevel => vec![Type::Bytes, Type::Int],
    }
}

/// Operand types of an xz function, in push order.
fn xz_operand_types(function: guion_model::XzFunction) -> Vec<Type> {
    use guion_model::XzFunction as X;
    match function {
        X::Compress => vec![Type::Bytes],
        X::CompressPreset => vec![Type::Bytes, Type::Int, Type::Bool, Type::Text],
        X::CompressFilters => vec![Type::Bytes, Type::Text, Type::Text],
        X::Decompress => vec![Type::Bytes, Type::Int],
        X::DecompressMemlimit | X::AloneDecompress => vec![Type::Bytes, Type::Int, Type::Int],
        X::AloneCompress => vec![Type::Bytes, Type::Int, Type::Bool],
        X::AloneCompressFilters | X::RawCompress => vec![Type::Bytes, Type::Text],
        X::RawDecompress => vec![Type::Bytes, Type::Text, Type::Int, Type::Int],
    }
}

/// Operand types of a Brotli function, in push order.
fn brotli_operand_types(function: guion_model::BrotliFunction) -> Vec<Type> {
    use guion_model::BrotliFunction as B;
    match function {
        B::Compress => vec![Type::Bytes],
        B::Decompress => vec![Type::Bytes, Type::Int],
        B::CompressLevel | B::DecompressWindow => vec![Type::Bytes, Type::Int, Type::Int],
    }
}

/// Operand types of a zstd function, in push order.
fn zstd_operand_types(function: guion_model::ZstdFunction) -> Vec<Type> {
    use guion_model::ZstdFunction as Z;
    match function {
        Z::CompressLevel => vec![Type::Bytes, Type::Int],
        Z::TrainDictionary => vec![Type::List(Box::new(Type::Bytes)), Type::Int],
        Z::CompressWithDictionary | Z::DecompressWithDictionary => {
            vec![Type::Bytes, Type::Bytes, Type::Int]
        }
        Z::CompressParallel | Z::CompressLong | Z::DecompressWindow => {
            vec![Type::Bytes, Type::Int, Type::Int]
        }
    }
}

#[cfg(test)]
mod host_call_tests {
    use super::*;
    use guion_model::{BigInt, ExternalFunction, Function, Instruction, Span};

    fn artifact(kind: ExternalKind, ops: Vec<Op>, parameters: Vec<Type>) -> Artifact {
        let mut code = vec![Instruction {
            op: Op::Const(Value::Int(BigInt::from_usize(1))),
            span: Span::default(),
        }];
        code.extend(ops.into_iter().map(|op| Instruction {
            op,
            span: Span::default(),
        }));
        code.push(Instruction {
            op: Op::Return,
            span: Span::default(),
        });
        Artifact {
            format_version: Artifact::CURRENT_VERSION,
            build_metadata: None,
            compiled_source_sha256: None,
            source_name: "x".into(),
            sources: vec!["x".into()],
            entry: "main".into(),
            functions: vec![Function {
                name: "main".into(),
                parameters: vec![],
                result: Type::Int,
                local_count: 0,
                code,
            }],
            externals: vec![ExternalFunction {
                kind,
                name: "ping".into(),
                module: "app".into(),
                callable: "ping".into(),
                parameter_names: (0..parameters.len()).map(|i| format!("p{i}")).collect(),
                parameters,
                result: Type::Int,
            }],
            records: vec![],
        }
    }

    #[test]
    fn host_call_on_a_host_external_verifies() {
        verify(&artifact(
            ExternalKind::Host,
            vec![Op::HostCall(0, 1)],
            vec![Type::Int],
        ))
        .unwrap();
    }

    #[test]
    fn host_call_on_a_python_external_is_invalid() {
        let error = verify(&artifact(
            ExternalKind::Python,
            vec![Op::HostCall(0, 1)],
            vec![Type::Int],
        ))
        .unwrap_err();
        assert!(error.message.contains("host call"), "{}", error.message);
    }

    #[test]
    fn python_calls_on_a_host_external_are_invalid() {
        let call = verify(&artifact(
            ExternalKind::Host,
            vec![Op::PythonCall(0, 1)],
            vec![Type::Int],
        ))
        .unwrap_err();
        assert!(call.message.contains("Python call"), "{}", call.message);
        let keyword = verify(&artifact(
            ExternalKind::Host,
            vec![Op::PythonCallKw(0, 1, vec![])],
            vec![Type::Int],
        ))
        .unwrap_err();
        assert!(keyword.message.contains("Python"), "{}", keyword.message);
    }

    #[test]
    fn host_call_argument_count_and_index_are_checked() {
        let too_many = verify(&artifact(
            ExternalKind::Host,
            vec![Op::HostCall(0, 2)],
            vec![Type::Int],
        ))
        .unwrap_err();
        assert!(
            too_many.message.contains("host call"),
            "{}",
            too_many.message
        );
        let too_few = verify(&artifact(
            ExternalKind::Host,
            vec![Op::HostCall(0, 0)],
            vec![Type::Int],
        ))
        .unwrap_err();
        assert!(too_few.message.contains("host call"), "{}", too_few.message);
        let missing = verify(&artifact(
            ExternalKind::Host,
            vec![Op::HostCall(3, 1)],
            vec![Type::Int],
        ))
        .unwrap_err();
        assert!(missing.message.contains("host call"), "{}", missing.message);
    }

    #[test]
    fn host_call_argument_types_are_checked_on_the_stack() {
        let error = verify(&artifact(
            ExternalKind::Host,
            vec![Op::HostCall(0, 1)],
            vec![Type::Text],
        ))
        .unwrap_err();
        assert!(error.message.contains("type mismatch"), "{}", error.message);
    }

    #[test]
    fn host_external_signatures_and_targets_are_checked() {
        let error = verify(&artifact(
            ExternalKind::Host,
            vec![Op::HostCall(0, 1)],
            vec![Type::JsonError],
        ))
        .unwrap_err();
        assert!(error.message.contains("host boundary"), "{}", error.message);
        let mut bad_target = artifact(
            ExternalKind::Host,
            vec![Op::HostCall(0, 1)],
            vec![Type::Int],
        );
        bad_target.externals[0].callable = "Ping".into();
        let error = verify(&bad_target).unwrap_err();
        assert!(
            error.message.contains("invalid target"),
            "{}",
            error.message
        );
    }
}

#[cfg(test)]
mod stack_tests {
    use super::*;
    use guion_model::{BigInt, Function, Instruction, Span};

    /// `fn main() -> Int` with two locals and these instructions.
    fn check(ops: Vec<Op>) -> Result<(), String> {
        let artifact = Artifact {
            format_version: Artifact::CURRENT_VERSION,
            build_metadata: None,
            compiled_source_sha256: None,
            source_name: "x".into(),
            sources: vec!["x".into()],
            entry: "main".into(),
            functions: vec![Function {
                name: "main".into(),
                parameters: vec![],
                result: Type::Int,
                local_count: 2,
                code: ops
                    .into_iter()
                    .map(|op| Instruction {
                        op,
                        span: Span::default(),
                    })
                    .collect(),
            }],
            externals: vec![],
            records: vec![],
        };
        verify(&artifact).map_err(|error| error.message)
    }

    fn int() -> Op {
        Op::Const(Value::Int(BigInt::from_usize(1)))
    }

    fn yes() -> Op {
        Op::Const(Value::Bool(true))
    }

    fn inconsistent(at: usize) -> Result<(), String> {
        Err(format!(
            "function `main`: inconsistent stack types at instruction {at}"
        ))
    }

    #[test]
    fn paths_that_join_with_equal_stacks_are_accepted() {
        // Both ways push an Int above the Int already there.
        assert_eq!(
            check(vec![
                int(),
                yes(),
                Op::JumpIfFalse(5),
                int(),
                Op::Jump(6),
                int(),
                Op::Add,
                Op::Return,
            ]),
            Ok(())
        );
    }

    #[test]
    fn paths_that_join_with_different_stacks_are_refused() {
        // One way leaves a value more than the other.
        assert_eq!(
            check(vec![
                yes(),
                Op::JumpIfFalse(4),
                int(),
                int(),
                int(),
                Op::Return
            ]),
            inconsistent(4)
        );
        // The same height, with another type on top.
        assert_eq!(
            check(vec![
                yes(),
                Op::JumpIfFalse(4),
                int(),
                Op::Jump(5),
                yes(),
                Op::Pop,
                int(),
                Op::Return,
            ]),
            inconsistent(5)
        );
        // The same height and top, with another type further down.
        assert_eq!(
            check(vec![
                yes(),
                Op::JumpIfFalse(5),
                int(),
                int(),
                Op::Jump(7),
                yes(),
                int(),
                Op::Pop,
                Op::Pop,
                int(),
                Op::Return,
            ]),
            inconsistent(7)
        );
    }

    #[test]
    fn a_local_the_paths_give_different_types_cannot_be_read() {
        let branches = |last: Op| {
            vec![
                yes(),
                Op::JumpIfFalse(5),
                int(),
                Op::Store(0),
                Op::Jump(7),
                yes(),
                Op::Store(0),
                last,
                Op::Pop,
                int(),
                Op::Return,
            ]
        };
        assert_eq!(check(branches(int())), Ok(()));
        assert_eq!(
            check(branches(Op::Load(0))),
            Err("function `main`: read of uninitialized local at instruction 7".into())
        );
        // A local only one path writes holds nothing after them.
        assert_eq!(
            check(vec![
                yes(),
                Op::JumpIfFalse(4),
                int(),
                Op::Store(1),
                Op::Load(1),
                Op::Return
            ]),
            Err("function `main`: read of uninitialized local at instruction 4".into())
        );
    }

    #[test]
    fn a_loop_that_changes_a_local_is_refused_and_one_that_grows_the_stack_is_refused() {
        // The loop reads the local, then stores another type in it: the second turn cannot read it.
        assert_eq!(
            check(vec![
                int(),
                Op::Store(0),
                Op::Load(0),
                Op::Pop,
                yes(),
                Op::Store(0),
                yes(),
                Op::JumpIfFalse(9),
                Op::Jump(2),
                int(),
                Op::Return,
            ]),
            Err("function `main`: read of uninitialized local at instruction 2".into())
        );
        assert_eq!(check(vec![int(), Op::Jump(0)]), inconsistent(0));
    }
}
