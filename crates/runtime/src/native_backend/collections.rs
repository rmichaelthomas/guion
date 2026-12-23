//! Which functions that change a list, map or set through `Op::Collection` and
//! `Op::CollectionLocal` machine code can run, holding to what the interpreter copies and
//! charges: it counts who holds a value as it runs, and machine code has to know the same from
//! how the function is written and from the names it can compare as it runs.

use super::*;
use guion_model::CollectionFunction;

/// The list local an instruction updates in place.
pub(super) fn list_update_slot(op: &Op) -> Option<usize> {
    match op {
        Op::ListSetLocal(slot) => Some(*slot),
        Op::CollectionLocal(CollectionFunction::TakeItem, slot) => Some(*slot),
        op => list_growth_slot(op),
    }
}

/// The list local an instruction adds an item to or takes one from.
pub(super) fn list_growth_slot(op: &Op) -> Option<usize> {
    match op {
        Op::ListPushLocal(slot)
        | Op::CollectionLocal(
            CollectionFunction::ListInsert | CollectionFunction::ListRemove,
            slot,
        ) => Some(*slot),
        _ => None,
    }
}

/// Whether a function hands back a collection with one holder, whatever it was given.
pub(super) fn makes_fresh_list(function: CollectionFunction) -> bool {
    matches!(
        function,
        CollectionFunction::ListInsert
            | CollectionFunction::ListRemove
            | CollectionFunction::MapValues
            | CollectionFunction::IntMapKeys
            | CollectionFunction::IntMapValues
    )
}

/// Whether a function changes a map or a set, which the arena holds as the interpreter's value.
pub(super) fn updates_value(function: CollectionFunction) -> bool {
    matches!(
        function,
        CollectionFunction::MapRemove
            | CollectionFunction::SetAdd
            | CollectionFunction::SetRemove
            | CollectionFunction::SetUnion
            | CollectionFunction::SetIntersection
            | CollectionFunction::SetDifference
    )
}

/// A list of `Int`, `Float64` or `Bool`.
pub(crate) fn is_number_list(ty: &Type) -> bool {
    matches!(ty, Type::List(item) if native_scalar(item))
}

/// A list of such lists, whose rows are updated in place.
pub(crate) fn is_number_rows(ty: &Type) -> bool {
    matches!(ty, Type::List(row) if is_number_list(row))
}

fn is_set(ty: &Type) -> bool {
    matches!(ty, Type::Record(name) if guion_model::is_set_name(name))
}

fn is_set_record(index: usize, records: &[guion_model::RecordDefinition]) -> bool {
    records
        .get(index)
        .is_some_and(|record| guion_model::is_set_name(&record.name))
}

/// The locals the compiler keeps a row in while it updates it (`set grid[i][j] = v`): every
/// store into one is of a row just taken out of a list, or of `Unit` once it is back.
pub(super) fn taken_row_locals(function: &Function) -> Vec<bool> {
    let mut taken = vec![false; function.local_count];
    if !function.code.iter().any(|instruction| {
        matches!(
            instruction.op,
            Op::CollectionLocal(CollectionFunction::TakeItem, _)
        )
    }) {
        return taken;
    }
    let mut other = vec![false; function.local_count];
    for (ip, instruction) in function.code.iter().enumerate() {
        let Op::Store(slot) = instruction.op else {
            continue;
        };
        let (Some(taken), Some(other)) = (taken.get_mut(slot), other.get_mut(slot)) else {
            continue;
        };
        match ip.checked_sub(1).map(|before| &function.code[before].op) {
            Some(Op::CollectionLocal(CollectionFunction::TakeItem, _)) => *taken = true,
            Some(Op::Const(Value::Unit)) => {}
            _ => *other = true,
        }
    }
    for (slot, taken) in taken.iter_mut().enumerate() {
        *taken &= !other[slot] && slot >= function.parameters.len();
    }
    taken
}

/// Whether a list the local `slot` is given is written as a list of lists.
fn holds_lists(
    function: &Function,
    functions: &[Function],
    slot: usize,
    seen: &mut Vec<usize>,
) -> bool {
    let nested = |ty: &Type| matches!(ty, Type::List(item) if matches!(**item, Type::List(_)));
    if seen.contains(&slot) {
        return false;
    }
    seen.push(slot);
    if function.parameters.get(slot).is_some_and(nested) {
        return true;
    }
    function.code.windows(2).enumerate().any(|(at, pair)| {
        matches!(pair[1].op, Op::Store(stored) if stored == slot)
            && match &pair[0].op {
                Op::MakeTypedList(item) => matches!(item, Type::List(_)),
                Op::MakeList(_) => at.checked_sub(1).is_some_and(|before| {
                    matches!(
                        function.code[before].op,
                        Op::MakeList(_) | Op::MakeTypedList(_) | Op::List(_)
                    )
                }),
                Op::Constant(constant) => nested(&constant.ty),
                Op::Call(target, _) => functions
                    .get(*target)
                    .is_some_and(|callee| nested(&callee.result)),
                Op::Load(from) => holds_lists(function, functions, *from, seen),
                _ => false,
            }
    })
}

/// The locals whose lists rows are taken out of or put in, under any name: who holds one is
/// compared at each update.
pub(super) fn row_list_locals(function: &Function, functions: &[Function]) -> Vec<bool> {
    local_fact(LocalFact::RowLists, function, || {
        find_row_list_locals(function, functions)
    })
}

fn find_row_list_locals(function: &Function, functions: &[Function]) -> Vec<bool> {
    let mut lists = vec![false; function.local_count];
    let mut asked = vec![false; function.local_count];
    for instruction in &function.code {
        let slot = match instruction.op {
            Op::CollectionLocal(CollectionFunction::TakeItem, slot) => slot,
            Op::ListSetLocal(slot)
                if !asked
                    .get_mut(slot)
                    .is_none_or(|asked| std::mem::replace(asked, true))
                    && holds_lists(function, functions, slot, &mut Vec::new()) =>
            {
                slot
            }
            _ => continue,
        };
        if let Some(entry) = lists.get_mut(slot) {
            *entry = true;
        }
    }
    // A copy from one local to another gives a list of rows a second name.
    let copies: Vec<(usize, usize)> = function
        .code
        .windows(2)
        .filter_map(|pair| match (&pair[0].op, &pair[1].op) {
            (Op::Load(from), Op::Store(to)) => Some((*from, *to)),
            _ => None,
        })
        .collect();
    loop {
        let before = lists.iter().filter(|list| **list).count();
        if before == 0 {
            return lists;
        }
        for (from, to) in &copies {
            if lists[*from] || lists[*to] {
                lists[*from] = true;
                lists[*to] = true;
            }
        }
        if lists.iter().filter(|list| **list).count() == before {
            return lists;
        }
    }
}

/// Whether the function takes rows out of a list of rows or sets one, and so counts who holds the
/// lists of rows and the rows it can name (see `native_rows`).
pub(crate) fn tracks_rows(function: &Function, functions: &[Function]) -> bool {
    row_list_locals(function, functions).contains(&true)
}

/// The type each local holds wherever it holds anything but `Unit`.
pub(crate) fn local_types(function: &Function, states: &NativeTypeStates) -> Vec<Option<Type>> {
    let mut types: Vec<Option<Type>> = vec![None; function.local_count];
    for (index, ty) in function.parameters.iter().enumerate() {
        types[index] = Some(ty.clone());
    }
    for (ip, instruction) in function.code.iter().enumerate() {
        if let Op::Store(slot) = instruction.op {
            let stored = states
                .stack_at_ip
                .get(ip)
                .and_then(Option::as_ref)
                .and_then(|stack| stack.last());
            if let (Some(stored), Some(ty)) = (stored, types.get_mut(slot)) {
                if *stored != Type::Unit {
                    *ty = Some(stored.clone());
                }
            }
        }
    }
    types
}

/// The locals whose lists, maps or sets are compared at run time to tell who holds one. The
/// interpreter's slots hold a value until a store replaces it, so these are carried over every
/// safepoint, used again or not.
pub(crate) fn compared_locals(
    function: &Function,
    functions: &[Function],
    states: &NativeTypeStates,
    records: &[guion_model::RecordDefinition],
) -> Vec<bool> {
    let types = local_types(function, states);
    let rows = tracks_rows(function, functions);
    let lists = !followed_list_locals(function, functions).is_empty();
    let mut updated: Vec<Type> = Vec::new();
    let mut set_maps: Vec<Type> = Vec::new();
    for (ip, instruction) in function.code.iter().enumerate() {
        let slot = match instruction.op {
            Op::CollectionLocal(changed, slot) if updates_value(changed) => slot,
            Op::MapSet => match function.code.get(ip + 1).map(|next| &next.op) {
                Some(Op::Store(slot)) => {
                    if let Some(Some(ty)) = types.get(*slot) {
                        if !set_maps.contains(ty) {
                            set_maps.push(ty.clone());
                        }
                    }
                    *slot
                }
                _ => continue,
            },
            _ => continue,
        };
        if let Some(Some(ty)) = types.get(slot) {
            if !updated.contains(ty) {
                updated.push(ty.clone());
            }
        }
    }
    types
        .iter()
        .map(|ty| {
            ty.as_ref().is_some_and(|ty| {
                (rows && (is_number_list(ty) || is_number_rows(ty)))
                    || (lists && is_number_list(ty))
                    || updated.contains(ty)
                    || set_maps.iter().any(|map| {
                        native_value_record(ty, records) && may_contain_map(ty, map, records)
                    })
            })
        })
        .collect()
}

/// Whether a type holds a list of rows of numbers, or a row, inside something else.
fn holds_rows(ty: &Type, records: &[guion_model::RecordDefinition], depth: usize) -> bool {
    if depth > 8 {
        return true;
    }
    let inner =
        |ty: &Type| is_number_list(ty) || is_number_rows(ty) || holds_rows(ty, records, depth + 1);
    match ty {
        Type::List(item) if native_scalar(item) => false,
        Type::List(item) | Type::Option(item) | Type::Map(item) => inner(item),
        Type::Result(ok, error) => inner(ok) || inner(error),
        Type::Record(name) => records
            .iter()
            .find(|record| record.name == *name)
            .is_none_or(|record| record.fields.iter().any(|field| inner(&field.ty))),
        Type::Fn(_, _) => true,
        _ => false,
    }
}

/// The first instruction of a function that takes rows (or of one it calls, reported at the
/// call) that puts a list of rows, or a row, where machine code cannot see who holds it.
///
/// A row is held by lists of rows and by locals, and both are followed: a literal of rows, a
/// push, an update, a copy to another local, a call and a return keep it so. Anything else that
/// makes a value holding a row out of one (a record, a slice of a list of rows, a closure) does
/// not, and neither does a value that already holds one.
pub(super) fn rows_blocker(
    function: &Function,
    functions: &[Function],
    records: &[guion_model::RecordDefinition],
    states: &NativeTypeStates,
) -> Option<usize> {
    let row = |ty: &Type| is_number_list(ty) || is_number_rows(ty);
    for (ip, instruction) in function.code.iter().enumerate() {
        let Some(stack) = states.stack_at_ip.get(ip).and_then(Option::as_ref) else {
            continue;
        };
        let op = &instruction.op;
        let result = states
            .stack_at_ip
            .get(ip + 1)
            .and_then(Option::as_ref)
            .and_then(|stack| stack.last());
        let pops = match op {
            Op::Load(_)
            | Op::Store(_)
            | Op::Pop
            | Op::Return
            | Op::Index
            | Op::MakeTypedList(_)
            | Op::Constant(_)
            | Op::ListPushLocal(_)
            | Op::ListSetLocal(_)
            | Op::CollectionLocal(_, _) => continue,
            Op::MakeList(_) => {
                if result.is_some_and(|ty| !is_number_rows(ty) && holds_rows(ty, records, 0)) {
                    return Some(ip);
                }
                continue;
            }
            Op::Call(target, argc) => {
                let given = stack.len().checked_sub(*argc).map(|start| &stack[start..]);
                let takes = given.is_some_and(|given| given.iter().any(row));
                let hands_back =
                    result.is_some_and(|ty| is_number_rows(ty) || holds_rows(ty, records, 0));
                if takes && hands_back && !rows_stay_followed(*target, functions, records) {
                    return Some(ip);
                }
                continue;
            }
            op => match stack_effect(op) {
                Some((pops, _)) => pops,
                None => return Some(ip),
            },
        };
        let given = stack.len().checked_sub(pops).map(|start| &stack[start..]);
        let takes = given.is_some_and(|given| given.iter().any(row));
        if takes && result.is_some_and(|ty| is_number_rows(ty) || holds_rows(ty, records, 0)) {
            return Some(ip);
        }
    }
    None
}

thread_local! {
    static ROW_CALLEES: std::cell::RefCell<Vec<usize>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Whether what a callee hands back holds the rows it was given only as a list of rows does.
fn rows_stay_followed(
    target: usize,
    functions: &[Function],
    records: &[guion_model::RecordDefinition],
) -> bool {
    let Some(callee) = functions.get(target) else {
        return false;
    };
    if !is_number_rows(&callee.result) {
        return false;
    }
    if ROW_CALLEES.with(|open| open.borrow().contains(&target) || open.borrow().len() > 8) {
        return false;
    }
    ROW_CALLEES.with(|open| open.borrow_mut().push(target));
    let mut blocking_ip = None;
    let followed = infer_native_types(callee, functions, records, &mut blocking_ip)
        .is_some_and(|states| rows_blocker(callee, functions, records, &states).is_none());
    ROW_CALLEES.with(|open| open.borrow_mut().pop());
    followed
}

/// Whether the row local `slot`, loaded at `ip`, goes into a list of rows there, and nothing
/// updates or hands it back from then until a store replaces it: from then on the list holds the
/// row too, and an update would find a second holder.
pub(super) fn row_joins_a_list(flow: &ListFlow<'_>, ip: usize, slot: usize) -> bool {
    let function = flow.function;
    let Some((consumer, operand)) = result_consumer(flow, ip) else {
        return false;
    };
    let joins = match &function.code[consumer].op {
        Op::ListPushLocal(outer) => *outer != slot,
        Op::ListSetLocal(outer) => *outer != slot && operand == 1,
        Op::CollectionLocal(CollectionFunction::ListInsert, outer) => {
            *outer != slot && operand == 1
        }
        Op::MakeList(_) => true,
        _ => false,
    };
    if !joins {
        return false;
    }
    let mut seen = vec![false; function.code.len()];
    let mut pending = vec![consumer + 1];
    while let Some(at) = pending.pop() {
        let Some(instruction) = function.code.get(at) else {
            continue;
        };
        if std::mem::replace(&mut seen[at], true) {
            continue;
        }
        let op = &instruction.op;
        if list_update_slot(op) == Some(slot) {
            return false;
        }
        match op {
            Op::Store(stored) if *stored == slot => {}
            Op::Load(loaded)
                if *loaded == slot
                    && matches!(
                        function.code.get(at + 1).map(|next| &next.op),
                        Some(Op::Return)
                    ) =>
            {
                return false;
            }
            Op::Return => {}
            Op::Jump(target) => pending.push(*target),
            Op::JumpIfFalse(target) => {
                pending.push(*target);
                pending.push(at + 1);
            }
            _ => pending.push(at + 1),
        }
    }
    true
}

/// How a stack form (`list_insert(xs, i, v)` that hands back a list, `set_add(s, x)` that hands
/// back a set) finds the collection it is given.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Operand {
    /// Something holds it too: the update copies it.
    Held,
    /// It was made for this instruction: the update changes it.
    Fresh,
}

/// Whether the collection a stack form is given is held elsewhere. `None` when it is not known.
pub(crate) fn collection_operand(
    function: &Function,
    functions: &[Function],
    ip: usize,
) -> Option<Operand> {
    let flow = ListFlow::new(function, functions)?;
    collection_operand_in(&flow, ip)
}

fn collection_operand_in(flow: &ListFlow<'_>, ip: usize) -> Option<Operand> {
    let Op::Collection(changed) = &flow.function.code.get(ip)?.op else {
        return None;
    };
    let producer = operand_producer(flow, ip, changed.arity().checked_sub(1)?)?;
    match &flow.function.code[producer].op {
        Op::Load(_) | Op::Constant(_) | Op::Index => Some(Operand::Held),
        Op::MakeList(_) | Op::MakeTypedList(_) | Op::List(_) | Op::MakeTypedMap(_) => {
            Some(Operand::Fresh)
        }
        Op::Collection(_) => Some(Operand::Fresh),
        Op::Call(target, _) if function_returns_fresh_lists(flow.functions, *target) => {
            Some(Operand::Fresh)
        }
        Op::Call(target, _) if returns_fresh_value(flow.functions, *target, 0) => {
            Some(Operand::Fresh)
        }
        // `{1, 2}`: a set made of the map just made for it.
        Op::MakeRecord(_, 1) => matches!(
            flow.function.code.get(producer.checked_sub(1)?)?.op,
            Op::MakeTypedMap(_) | Op::Collection(_) | Op::MapSet
        )
        .then_some(Operand::Fresh),
        _ => None,
    }
}

/// Follows the maps and sets a function updates in place, as `OwnerTracking` follows lists: the
/// interpreter finds a second holder exactly when another local of the function (or a value on
/// its stack) is the same handle.
struct ValueFlow<'a> {
    flow: ListFlow<'a>,
    records: &'a [guion_model::RecordDefinition],
    depth: usize,
}

impl ValueFlow<'_> {
    /// Whether the instruction at `producer` leaves a map or set the function follows.
    fn source(&self, producer: usize, assumed: &mut Vec<usize>) -> bool {
        let function = self.flow.function;
        match &function.code[producer].op {
            Op::MakeTypedMap(_) | Op::Constant(_) => true,
            Op::MapSet => operand_producer(&self.flow, producer, 2)
                .is_some_and(|map| self.source(map, assumed)),
            Op::Collection(changed) if updates_value(*changed) => {
                collection_operand_in(&self.flow, producer).is_some()
            }
            Op::Collection(CollectionFunction::SetFromList) => true,
            Op::MakeRecord(record, 1) if is_set_record(*record, self.records) => {
                producer.checked_sub(1).is_some_and(|made| {
                    matches!(
                        function.code[made].op,
                        Op::MakeTypedMap(_) | Op::Collection(CollectionFunction::SetFromList)
                    )
                })
            }
            Op::Load(slot) => self.local(*slot, assumed),
            Op::Call(target, _) => {
                returns_fresh_value(self.flow.functions, *target, self.depth + 1)
            }
            _ => false,
        }
    }

    /// Whether the map or set the `Load` at `ip` leaves goes only where nothing keeps it, or to
    /// another local the function follows.
    fn use_keeps_nothing(&self, ip: usize, assumed: &mut Vec<usize>) -> bool {
        let function = self.flow.function;
        let Some((consumer, operand)) = result_consumer(&self.flow, ip) else {
            return false;
        };
        match &function.code[consumer].op {
            Op::MapHas | Op::Index | Op::Length | Op::MapKeys => operand == 0,
            Op::Equal | Op::NotEqual | Op::Return | Op::Pop | Op::Print => true,
            Op::Collection(_) => true,
            Op::CollectionLocal(changed, _) => updates_value(*changed),
            // The items of a set, read where they stand.
            Op::GetField(record, 0) if is_set_record(*record, self.records) => {
                matches!(result_consumer(&self.flow, consumer), Some((reader, 0))
                    if reads_a_map(&function.code[reader].op))
            }
            Op::MapSet => operand == 0,
            Op::Store(slot) => self.local(*slot, assumed),
            Op::Call(target, argc) => {
                self.depth < 4
                    && self.flow.functions.get(*target).is_some_and(|callee| {
                        callee.parameters.len() == *argc
                            && (callee.parameters[operand] != callee.result
                                || returns_fresh_value(
                                    self.flow.functions,
                                    *target,
                                    self.depth + 1,
                                ))
                            && ListFlow::new(callee, self.flow.functions).is_some_and(|flow| {
                                ValueFlow {
                                    flow,
                                    records: self.records,
                                    depth: self.depth + 1,
                                }
                                .local(operand, &mut Vec::new())
                            })
                    })
            }
            _ => false,
        }
    }

    /// Whether every map or set the local holds is one the function follows and every use of it
    /// keeps nothing.
    fn local(&self, slot: usize, assumed: &mut Vec<usize>) -> bool {
        if assumed.contains(&slot) {
            return true;
        }
        assumed.push(slot);
        let function = self.flow.function;
        let parameter = slot < function.parameters.len();
        function
            .code
            .iter()
            .enumerate()
            .all(|(ip, instruction)| match &instruction.op {
                Op::Store(stored) if *stored == slot => {
                    !parameter
                        && operand_producer(&self.flow, ip, 0)
                            .is_some_and(|producer| self.source(producer, assumed))
                }
                Op::CollectionLocal(_, updated) if *updated == slot => !parameter,
                Op::Load(loaded) if *loaded == slot => self.use_keeps_nothing(ip, assumed),
                _ => true,
            })
    }
}

/// Whether an instruction reads the map it is given first and keeps nothing of it.
fn reads_a_map(op: &Op) -> bool {
    matches!(
        op,
        Op::MapHas
            | Op::Length
            | Op::MapKeys
            | Op::Index
            | Op::Collection(
                CollectionFunction::MapValues
                    | CollectionFunction::IntMapKeys
                    | CollectionFunction::IntMapValues
            )
    )
}

/// Whether every map or set a function hands back is one it made, held by nothing else.
fn returns_fresh_value(functions: &[Function], target: usize, depth: usize) -> bool {
    let Some(function) = functions.get(target) else {
        return false;
    };
    if depth > 4 || !(matches!(function.result, Type::Map(_)) || is_set(&function.result)) {
        return false;
    }
    let Some(flow) = ListFlow::new(function, functions) else {
        return false;
    };
    // Only names are looked at below, so the records of the program are not needed.
    let values = ValueFlow {
        flow,
        records: &[],
        depth,
    };
    function.code.iter().enumerate().all(|(ip, instruction)| {
        !matches!(instruction.op, Op::Return)
            || operand_producer(&values.flow, ip, 0).is_some_and(|producer| {
                match &function.code[producer].op {
                    Op::MakeTypedMap(_) | Op::Constant(_) | Op::Collection(_) => true,
                    Op::MakeRecord(_, 1) => producer.checked_sub(1).is_some_and(|made| {
                        matches!(
                            function.code[made].op,
                            Op::MakeTypedMap(_) | Op::Collection(_)
                        )
                    }),
                    Op::Load(slot) => {
                        *slot >= function.parameters.len()
                            && function.code.iter().enumerate().all(|(at, inner)| {
                                match &inner.op {
                                    Op::Store(stored) if stored == slot => at
                                        .checked_sub(1)
                                        .is_some_and(|made| match &function.code[made].op {
                                            Op::MakeTypedMap(_)
                                            | Op::Constant(_)
                                            | Op::MapSet
                                            | Op::Collection(_)
                                            | Op::MakeRecord(_, 1) => true,
                                            Op::Call(callee, _) => {
                                                returns_fresh_value(functions, *callee, depth + 1)
                                            }
                                            _ => false,
                                        }),
                                    // Another name would hold it, but every name ends with the
                                    // call.
                                    _ => true,
                                }
                            })
                    }
                    _ => false,
                }
            })
    })
}

/// The first instruction that changes a map, set or list through `Op::Collection` where machine
/// code cannot tell what the interpreter would copy.
pub(super) fn collection_blocker(
    function: &Function,
    functions: &[Function],
    records: &[guion_model::RecordDefinition],
) -> Option<usize> {
    let mut values: Option<ValueFlow<'_>> = None;
    let mut followed = vec![None; function.local_count];
    for (ip, instruction) in function.code.iter().enumerate() {
        match &instruction.op {
            Op::CollectionLocal(changed, slot) if updates_value(*changed) => {
                if values.is_none() {
                    values = Some(ValueFlow {
                        flow: match ListFlow::new(function, functions) {
                            Some(flow) => flow,
                            None => return Some(ip),
                        },
                        records,
                        depth: 0,
                    });
                }
                let known = followed.get(*slot).copied().flatten().unwrap_or_else(|| {
                    values
                        .as_ref()
                        .is_some_and(|values| values.local(*slot, &mut Vec::new()))
                });
                if let Some(entry) = followed.get_mut(*slot) {
                    *entry = Some(known);
                }
                if !known {
                    return Some(ip);
                }
            }
            Op::Collection(changed)
                if (changed.updates_local()
                    && collection_operand(function, functions, ip).is_none())
                    || *changed == CollectionFunction::TakeItem =>
            {
                return Some(ip);
            }
            _ => {}
        }
    }
    None
}

/// The operands of an instruction that end with it: the items of a set read to look one up
/// (`x in s`), the text made for the lookup, and the map a set is made of. The arena lets go of
/// them as soon as it has run, as the interpreter does, so that the next change to the set finds
/// the holders the interpreter finds. Bit `k` is the operand `k`, 0 the
/// first the runtime is given.
pub(crate) fn released_operands(
    function: &Function,
    records: &[guion_model::RecordDefinition],
) -> Vec<u8> {
    let count = function.code.len();
    let mut plan = vec![0_u8; count];
    let sets = function
        .code
        .iter()
        .any(|instruction| match &instruction.op {
            Op::GetField(record, 0) | Op::MakeRecord(record, 1) => is_set_record(*record, records),
            Op::Collection(_) | Op::CollectionLocal(_, _) => true,
            _ => false,
        });
    if !sets {
        return plan;
    }
    let (Some(depths), targets) = (stack_depths(function), jump_targets(function)) else {
        return plan;
    };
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
        let releases = reads_a_map(op)
            || matches!(op, Op::MakeRecord(record, 1) if is_set_record(*record, records))
            || matches!(op, Op::Collection(changed) | Op::CollectionLocal(changed, _)
                if updates_value(*changed));
        // An update of a local is given what the local holds before what is on the stack.
        let first = usize::from(matches!(op, Op::CollectionLocal(_, _)));
        if releases && pops + first <= 8 {
            for operand in 0..pops {
                let Some(producer) = producers.get((depth - pops) + operand).copied().flatten()
                else {
                    continue;
                };
                let temporary = match &function.code[producer].op {
                    Op::GetField(record, 0) => is_set_record(*record, records),
                    Op::NumberToText => true,
                    Op::MakeTypedMap(_) => true,
                    Op::Collection(CollectionFunction::SetFromList) => {
                        matches!(op, Op::MakeRecord(_, _))
                    }
                    _ => false,
                };
                if temporary {
                    plan[ip] |= 1 << (operand + first);
                }
            }
        }
        producers.truncate(depth.saturating_sub(pops));
        producers.extend(std::iter::repeat_n(Some(ip), pushes));
    }
    plan
}

/// Whether a value of the record can hold a list.
pub(super) fn record_may_hold_a_list(
    record: usize,
    records: &[guion_model::RecordDefinition],
) -> bool {
    fn holds(ty: &Type, records: &[guion_model::RecordDefinition], depth: usize) -> bool {
        match ty {
            Type::Int
            | Type::Float64
            | Type::Bool
            | Type::Text
            | Type::Bytes
            | Type::Unit
            | Type::Array(_) => false,
            Type::Record(name) if depth < 8 => records
                .iter()
                .find(|record| record.name == *name)
                .is_none_or(|record| {
                    record
                        .fields
                        .iter()
                        .any(|field| holds(&field.ty, records, depth + 1))
                }),
            Type::Map(item) | Type::Option(item) if depth < 8 => holds(item, records, depth + 1),
            _ => true,
        }
    }
    records.get(record).is_none_or(|record| {
        record
            .fields
            .iter()
            .any(|field| holds(&field.ty, records, 0))
    })
}

/// The locals the compiler clears by storing `Unit` in them when it is done with what they held.
pub(super) fn cleared_locals(function: &Function) -> Vec<bool> {
    let mut cleared = vec![false; function.local_count];
    for pair in function.code.windows(2) {
        if let (Op::Const(Value::Unit), Op::Store(slot)) = (&pair[0].op, &pair[1].op) {
            if let Some(entry) = cleared.get_mut(*slot) {
                *entry = true;
            }
        }
    }
    cleared
}

/// The type a function of a collection hands back (the collection it leaves, for one that
/// changes it), or `None` when machine code does not run it on such operands.
pub(super) fn collection_type(
    function: CollectionFunction,
    operands: &[Type],
    records: &[guion_model::RecordDefinition],
) -> Option<Type> {
    let items = |ty: &Type| {
        native_scalar(ty)
            || matches!(ty, Type::Text)
            || is_number_list(ty)
            || matches!(ty, Type::Record(_) if native_value_record(ty, records))
    };
    let set_item = |set: &Type, item: &Type| match set {
        Type::Record(name) => match name.as_str() {
            "Set[Int]" => *item == Type::Int,
            "Set[Text]" => *item == Type::Text,
            _ => false,
        },
        _ => false,
    };
    match (function, operands) {
        (CollectionFunction::ListInsert, [Type::List(item), Type::Int, value])
            if **item == *value && items(value) && !matches!(value, Type::Record(_)) =>
        {
            Some(operands[0].clone())
        }
        (CollectionFunction::ListRemove, [Type::List(item), Type::Int])
            if items(item) && !matches!(**item, Type::Record(_)) =>
        {
            Some(operands[0].clone())
        }
        (CollectionFunction::MapRemove, [Type::Map(_), Type::Text]) => Some(operands[0].clone()),
        (CollectionFunction::SetAdd | CollectionFunction::SetRemove, [set, item])
            if set_item(set, item) =>
        {
            Some(set.clone())
        }
        (
            CollectionFunction::SetUnion
            | CollectionFunction::SetIntersection
            | CollectionFunction::SetDifference,
            [set, other],
        ) if is_set(set) && set == other => Some(set.clone()),
        (CollectionFunction::SetFromList, [Type::List(item)])
            if matches!(**item, Type::Int | Type::Text) =>
        {
            Some(Type::Map(Box::new(Type::Bool)))
        }
        (CollectionFunction::MapValues | CollectionFunction::IntMapValues, [Type::Map(item)])
            if items(item) =>
        {
            Some(Type::List(item.clone()))
        }
        (CollectionFunction::IntMapKeys, [Type::Map(_)]) => Some(Type::List(Box::new(Type::Int))),
        _ => None,
    }
}

/// The list locals an update may copy because something else in the function holds the list: the
/// rows taken out of lists of rows, those lists, and lists with another name
/// (`followed_list_locals`).
pub(crate) fn copied_updates(function: &Function, functions: &[Function]) -> Vec<bool> {
    let mut copied = taken_row_locals(function);
    for (slot, takes) in row_list_locals(function, functions).into_iter().enumerate() {
        copied[slot] |= takes && !list_local_is_exclusive_in(function, functions, slot);
    }
    for (slot, followed) in followed_list_locals(function, functions)
        .into_iter()
        .enumerate()
    {
        copied[slot] |= followed && !list_local_is_exclusive_in(function, functions, slot);
    }
    copied
}
