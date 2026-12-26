//! Updates of an item inside a map (`set m[k][i] = v`, `set m[k] = list_push(m[k], v)`,
//! `set m[a][b] = v`, `set m[k].field = v`).
//!
//! The compiler writes one as a run of instructions: take the item out of the map
//! (`CollectionFunction::TakeItem`), change it, put it back. Nothing else happens in between and
//! no jump lands there, so machine code does the whole run in one step on the interpreter's own
//! values (see `native_paths`). Here the run is recognised and, in the copy of the program machine
//! code is made from, replaced by the step and instructions that do nothing, as many as there
//! were: what is counted, and where each instruction is, stay as they are. The step is written as
//! a `map_remove`, which takes a key and changes a map in a local as it does.

use super::*;
use guion_model::{CollectionFunction, Instruction};

/// Where a key, an index or a value of an update comes from.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum PathOperand {
    Literal(Value),
    Local(usize),
}

/// One step from a value to one inside it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum PathStep {
    /// An item of a map or a list.
    Item(PathOperand),
    /// A field of a record, and how many it has.
    Field(usize),
}

/// What is done where the steps lead.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum PathChange {
    /// The value in a local takes the place of what the last step names.
    Put(usize),
    /// The operation changes the collection there, with the operands in these locals.
    Update(Op, Vec<usize>),
}

/// One update, from the `TakeItem` at `start` to before `end`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PathUpdate {
    pub(crate) end: usize,
    pub(crate) root: usize,
    pub(crate) steps: Vec<PathStep>,
    pub(crate) change: PathChange,
    /// The locals cleared on the way that hold operands.
    cleared: Vec<usize>,
}

impl PathUpdate {
    /// The locals the update reads, each once.
    pub(crate) fn locals(&self) -> Vec<usize> {
        let mut locals = Vec::new();
        let keys = self.steps.iter().filter_map(|step| match step {
            PathStep::Item(PathOperand::Local(slot)) => Some(*slot),
            _ => None,
        });
        let values = match &self.change {
            PathChange::Put(slot) => std::slice::from_ref(slot),
            PathChange::Update(_, slots) => slots,
        };
        for slot in keys.chain(values.iter().copied()) {
            if !locals.contains(&slot) {
                locals.push(slot);
            }
        }
        locals
    }
}

/// The updates of one function by the instruction each starts at.
pub(crate) type PathUpdates = std::collections::BTreeMap<usize, PathUpdate>;

struct Reader<'a> {
    code: &'a [Instruction],
    at: usize,
}

/// One way to read the change made to what a local holds: the local, then the steps and the
/// cleared locals found so far.
type Reading<R> = fn(&mut R, usize, &mut Vec<PathStep>, &mut Vec<usize>) -> Option<PathChange>;

impl Reader<'_> {
    fn op(&self, ahead: usize) -> Option<&Op> {
        self.code
            .get(self.at + ahead)
            .map(|instruction| &instruction.op)
    }

    fn take(&mut self, wanted: impl Fn(&Op) -> bool) -> Option<()> {
        wanted(self.op(0)?).then(|| self.at += 1)
    }

    fn load(&mut self, slot: usize) -> Option<()> {
        self.take(|op| matches!(op, Op::Load(loaded) if *loaded == slot))
    }

    fn store(&mut self, slot: usize) -> Option<()> {
        self.take(|op| matches!(op, Op::Store(stored) if *stored == slot))
    }

    fn clear(&mut self, slot: usize) -> Option<()> {
        self.take(|op| matches!(op, Op::Const(Value::Unit)))?;
        self.store(slot)
    }

    fn key(&mut self) -> Option<PathOperand> {
        let key = operand(self.op(0)?)?;
        self.at += 1;
        Some(key)
    }

    /// Puts what the local `from` holds back at `key` of the collection in `slot`.
    fn put(&mut self, slot: usize, key: &PathOperand, from: usize) -> Option<()> {
        let map = matches!(self.op(0)?, Op::Load(loaded) if *loaded == slot)
            && matches!(self.op(3)?, Op::MapSet);
        if map {
            self.load(slot)?;
        }
        (self.key()? == *key).then_some(())?;
        self.load(from)?;
        if map {
            self.take(|op| matches!(op, Op::MapSet))?;
            self.store(slot)
        } else {
            self.take(|op| matches!(op, Op::ListSetLocal(set) if *set == slot))
        }
    }

    /// The change made to what the local `slot` holds, as `Compiler::change` writes it.
    fn change(
        &mut self,
        slot: usize,
        steps: &mut Vec<PathStep>,
        cleared: &mut Vec<usize>,
    ) -> Option<PathChange> {
        if steps.len() > 8 {
            return None;
        }
        let (start, depth) = (self.at, steps.len());
        let readings: [Reading<Self>; 4] = [Self::field, Self::last_item, Self::item, Self::update];
        for reading in readings {
            let kept = cleared.len();
            if let Some(change) = reading(self, slot, steps, cleared) {
                return Some(change);
            }
            self.at = start;
            steps.truncate(depth);
            cleared.truncate(kept);
        }
        None
    }

    fn field(
        &mut self,
        slot: usize,
        steps: &mut Vec<PathStep>,
        cleared: &mut Vec<usize>,
    ) -> Option<PathChange> {
        let mut fields = Vec::new();
        let mut record = None;
        while let (Op::Load(loaded), Op::GetField(index, field), Op::Store(held)) =
            (self.op(0)?, self.op(1)?, self.op(2)?)
        {
            if *loaded != slot || *field != fields.len() || *record.get_or_insert(*index) != *index
            {
                break;
            }
            fields.push(*held);
            self.at += 3;
        }
        let record = record?;
        self.clear(slot)?;
        let mut change = None;
        if let (Op::Load(held), Op::Store(stored)) = (self.op(0)?, self.op(1)?) {
            if let Some(field) = fields.iter().position(|field| field == stored) {
                change = Some(PathChange::Put(*held));
                steps.push(PathStep::Field(field));
                self.at += 2;
            }
        }
        if change.is_none() {
            let (at, depth) = (self.at, steps.len());
            for (field, held) in fields.iter().enumerate() {
                steps.push(PathStep::Field(field));
                change = self.change(*held, steps, cleared);
                if change.is_some() {
                    break;
                }
                steps.truncate(depth);
                self.at = at;
            }
        }
        let change = change?;
        for held in &fields {
            self.load(*held)?;
        }
        self.take(|op| {
            matches!(op, Op::MakeRecord(made, count) if *made == record && *count == fields.len())
        })?;
        self.store(slot)?;
        for held in &fields {
            self.clear(*held)?;
        }
        Some(change)
    }

    fn last_item(
        &mut self,
        slot: usize,
        steps: &mut Vec<PathStep>,
        _: &mut Vec<usize>,
    ) -> Option<PathChange> {
        let first = usize::from(matches!(self.op(3)?, Op::MapSet));
        let key = operand(self.op(first)?)?;
        let Op::Load(held) = *self.op(first + 1)? else {
            return None;
        };
        self.put(slot, &key, held)?;
        steps.push(PathStep::Item(key));
        Some(PathChange::Put(held))
    }

    fn item(
        &mut self,
        slot: usize,
        steps: &mut Vec<PathStep>,
        cleared: &mut Vec<usize>,
    ) -> Option<PathChange> {
        let key = self.key()?;
        self.take(|op| {
            matches!(op, Op::CollectionLocal(CollectionFunction::TakeItem, taken) if *taken == slot)
        })?;
        self.taken(slot, key, steps, cleared)
    }

    /// The rest of a step into an item, once it is taken out.
    fn taken(
        &mut self,
        slot: usize,
        key: PathOperand,
        steps: &mut Vec<PathStep>,
        cleared: &mut Vec<usize>,
    ) -> Option<PathChange> {
        let Op::Store(held) = *self.op(0)? else {
            return None;
        };
        self.at += 1;
        steps.push(PathStep::Item(key.clone()));
        let change = self.change(held, steps, cleared)?;
        self.put(slot, &key, held)?;
        self.clear(held)?;
        Some(change)
    }

    fn update(
        &mut self,
        slot: usize,
        _: &mut Vec<PathStep>,
        cleared: &mut Vec<usize>,
    ) -> Option<PathChange> {
        let mut operands = Vec::new();
        while let Op::Load(operand) = self.op(0)? {
            operands.push(*operand);
            self.at += 1;
        }
        let op = self.op(0)?.clone();
        let changes = match &op {
            Op::ListPushLocal(changed) => *changed == slot && operands.len() == 1,
            Op::CollectionLocal(function, changed) => {
                *changed == slot
                    && *function != CollectionFunction::TakeItem
                    && function.updates_local()
                    && operands.len() + 1 == function.arity()
            }
            _ => false,
        };
        if !changes {
            return None;
        }
        self.at += 1;
        for operand in &operands {
            self.clear(*operand)?;
        }
        cleared.extend(&operands);
        Some(PathChange::Update(op, operands))
    }
}

fn operand(op: &Op) -> Option<PathOperand> {
    match op {
        Op::Const(value @ (Value::Int(_) | Value::Text(_))) => {
            Some(PathOperand::Literal(value.clone()))
        }
        Op::Load(slot) => Some(PathOperand::Local(*slot)),
        _ => None,
    }
}

/// The update that starts with the `TakeItem` at `start`, and whether it is one of a map (or of a
/// list).
fn path_update(function: &Function, targets: &[bool], start: usize) -> Option<(PathUpdate, bool)> {
    let Op::CollectionLocal(CollectionFunction::TakeItem, root) = function.code[start].op else {
        return None;
    };
    let key = operand(&function.code[start.checked_sub(1)?].op)?;
    let mut reader = Reader {
        code: &function.code,
        at: start + 1,
    };
    let (mut steps, mut cleared) = (Vec::new(), Vec::new());
    let change = reader.taken(root, key, &mut steps, &mut cleared)?;
    let end = reader.at;
    // The last item of a map is put back with `MapSet`, one of a list with `ListSetLocal`.
    let map = function.code[..end]
        .iter()
        .rev()
        .find_map(|instruction| match instruction.op {
            Op::MapSet => Some(true),
            Op::ListSetLocal(_) => Some(false),
            _ => None,
        })?;
    let inside = targets.get(start..end)?.contains(&true);
    let update = PathUpdate {
        end,
        root,
        steps,
        change,
        cleared,
    };
    (!inside && root >= function.parameters.len()).then_some((update, map))
}

/// `CollectionLocal` with this function, in the program machine code is made from only, is the
/// `TakeItem` of `set xs[i].field = v` on a list of records: the record is read and left in the
/// list (no program has that function in this form). The interpreter reads its fields, makes a new record of them and puts that in the list,
/// whoever else holds the old one, and so do the instructions that follow. What it copies of the
/// list as it takes the record is copied as the new one is put in.
pub(super) const READ_RECORD: CollectionFunction = CollectionFunction::IntMapValues;

/// Whether `update`, of a list, is one of a field of a record in it.
fn updates_a_field(update: &PathUpdate) -> bool {
    matches!(update.change, PathChange::Put(_))
        && update.steps.len() > 1
        && update.steps[1..]
            .iter()
            .all(|step| matches!(step, PathStep::Field(_)))
}

/// The updates of `function`, and the function with each written as one step. `None` when it has
/// none.
fn stepped(function: &Function) -> Option<(Function, PathUpdates)> {
    if !function.code.iter().any(|instruction| {
        matches!(
            instruction.op,
            Op::CollectionLocal(CollectionFunction::TakeItem, _)
        )
    }) {
        return None;
    }
    let targets = jump_targets(function);
    let mut updates = PathUpdates::new();
    let mut rewritten = false;
    let mut code = function.code.clone();
    let mut start = 0;
    while start < function.code.len() {
        let Some((update, map)) = path_update(function, &targets, start) else {
            start += 1;
            continue;
        };
        let end = update.end;
        if !map {
            if updates_a_field(&update) {
                code[start].op = Op::CollectionLocal(READ_RECORD, update.root);
                rewritten = true;
                start = end;
            } else {
                start += 1;
            }
            continue;
        }
        // The local the item was taken into. Machine code leaves `Unit` in it.
        let Op::Store(taken) = function.code[start + 1].op else {
            return None;
        };
        let mut idle = Vec::new();
        for slot in update.locals() {
            idle.extend([Op::Load(slot), Op::Pop]);
        }
        for slot in &update.cleared {
            idle.extend([Op::Const(Value::Unit), Op::Store(*slot)]);
        }
        let room = end - start - 1;
        if room
            .checked_sub(idle.len())
            .is_some_and(|left| left % 2 == 1)
        {
            idle.extend([Op::Const(Value::Bool(true)), Op::Not, Op::Pop]);
        }
        while idle.len() < room {
            idle.extend([Op::Const(Value::Unit), Op::Store(taken)]);
        }
        if idle.len() == room {
            for (instruction, op) in code[start + 1..end].iter_mut().zip(idle) {
                instruction.op = op;
            }
            code[start].op = Op::CollectionLocal(CollectionFunction::MapRemove, update.root);
            updates.insert(start, update);
        }
        start = end;
    }
    (rewritten || !updates.is_empty()).then(|| {
        let mut stepped = function.clone();
        stepped.code = code;
        (stepped, updates)
    })
}

/// The program machine code is made from, with updates inside maps written as one step each, and
/// those updates by function.
pub(super) fn step_updates(
    artifact: std::borrow::Cow<'_, Artifact>,
) -> (std::borrow::Cow<'_, Artifact>, Vec<PathUpdates>) {
    let mut updates = vec![PathUpdates::new(); artifact.functions.len()];
    let mut artifact = artifact;
    for (index, found) in updates.iter_mut().enumerate() {
        if let Some((function, inside)) = stepped(&artifact.functions[index]) {
            artifact.to_mut().functions[index] = function;
            *found = inside;
        }
    }
    (artifact, updates)
}

/// The types of what an update steps through, the map it starts from first. `None` where a step
/// does not fit the type.
pub(crate) fn path_types(
    update: &PathUpdate,
    root: &Type,
    records: &[guion_model::RecordDefinition],
) -> Option<Vec<Type>> {
    let mut types = vec![root.clone()];
    let last = update.steps.len() - usize::from(matches!(update.change, PathChange::Put(_)));
    for step in &update.steps[..last] {
        let inner = match (step, types.last()?) {
            (PathStep::Item(_), Type::Map(item) | Type::List(item)) => (**item).clone(),
            (PathStep::Field(field), Type::Record(name)) => records
                .iter()
                .find(|record| record.name == *name)?
                .fields
                .get(*field)?
                .ty
                .clone(),
            _ => return None,
        };
        types.push(inner);
    }
    Some(types)
}

/// Every type inside `ty`, itself included, that something else could hold a value of too.
pub(super) fn held_types_inside(
    ty: &Type,
    records: &[guion_model::RecordDefinition],
    found: &mut Vec<Type>,
) {
    if found.contains(ty) {
        return;
    }
    match ty {
        Type::Map(item) | Type::List(item) => {
            found.push(ty.clone());
            held_types_inside(item, records, found);
        }
        Type::Option(item) => held_types_inside(item, records, found),
        Type::Result(ok, error) => {
            held_types_inside(ok, records, found);
            held_types_inside(error, records, found);
        }
        Type::Record(name) => {
            if let Some(record) = records.iter().find(|record| record.name == *name) {
                found.push(ty.clone());
                for field in &record.fields {
                    held_types_inside(&field.ty, records, found);
                }
            }
        }
        _ => {}
    }
}

/// Whether machine code holds values of the type as the interpreter does, or as handles of such
/// values, so that what else holds something inside one can be looked up.
pub(super) fn holds_interpreter_values(
    ty: &Type,
    records: &[guion_model::RecordDefinition],
) -> bool {
    match ty {
        Type::Map(_) => true,
        Type::Record(name) => records
            .iter()
            .find(|record| record.name == *name)
            .is_some_and(|record| !native_record_has_native_layout(record, records)),
        Type::List(item) | Type::Option(item) => holds_interpreter_values(item, records),
        Type::Result(ok, error) => {
            holds_interpreter_values(ok, records) || holds_interpreter_values(error, records)
        }
        _ => false,
    }
}

/// Which lists the updates of one function change inside a map.
struct ChangedLists<'a> {
    lists: Vec<Type>,
    records: &'a [guion_model::RecordDefinition],
}

impl ChangedLists<'_> {
    fn inside(&self, ty: &Type) -> bool {
        self.lists
            .iter()
            .any(|list| list == ty || may_contain_value(ty, list, self.records))
    }

    /// Whether machine code holds a value of the type in a form of its own that has such a list
    /// in it: a list read out of a map is copied into that form, and which list it was is lost.
    fn copied(&self, ty: &Type) -> bool {
        match ty {
            Type::List(_) => self.inside(ty),
            Type::Option(item) => self.copied(item),
            Type::Result(ok, error) => self.copied(ok) || self.copied(error),
            Type::Record(name) => self
                .records
                .iter()
                .find(|record| record.name == *name)
                .is_some_and(|record| {
                    native_record_has_native_layout(record, self.records)
                        && record.fields.iter().any(|field| self.copied(&field.ty))
                }),
            _ => false,
        }
    }
}

/// Whether the updates of the list local `slot` are all `set xs[i] = v` (`Some(true)`), all
/// pushes or pushes and sets, each decided as a push is (`Some(false)`), or of another kind.
fn op_of_update(function: &Function, slot: usize) -> Option<bool> {
    let mut sets_only = true;
    for instruction in &function.code {
        match instruction.op {
            Op::ListSetLocal(updated) if updated == slot => {}
            Op::ListPushLocal(updated) if updated == slot => sets_only = false,
            ref op if collections::list_update_slot(op) == Some(slot) => return None,
            _ => {}
        }
    }
    Some(sets_only)
}

/// The first instruction that gives a list inside a map a second holder machine code cannot see,
/// where an update of such a list may follow. The interpreter would copy the list there.
pub(super) fn unseen_holder(
    function: &Function,
    functions: &[Function],
    records: &[guion_model::RecordDefinition],
    states: &NativeTypeStates,
    updates: &PathUpdates,
) -> Option<usize> {
    let mut changed = ChangedLists {
        lists: Vec::new(),
        records,
    };
    for (start, update) in updates {
        let Some(locals) = states.locals_at_ip.get(*start).and_then(Option::as_ref) else {
            continue;
        };
        let Some(types) = locals
            .get(update.root)
            .and_then(Option::as_ref)
            .and_then(|root| path_types(update, root, records))
        else {
            return Some(*start);
        };
        for ty in types {
            if matches!(ty, Type::List(_)) && !changed.lists.contains(&ty) {
                changed.lists.push(ty);
            }
        }
    }
    let stored = function
        .code
        .iter()
        .any(|instruction| matches!(instruction.op, Op::MapSet | Op::MakeMap(_)));
    if changed.lists.is_empty() && !stored {
        return None;
    }
    let Some(flow) = ListFlow::new(function, functions) else {
        return updates.keys().next().copied();
    };
    let made = if changed.lists.is_empty() {
        Vec::new()
    } else {
        locals_made_here(&flow)
    };
    let last = |ip: usize| {
        states
            .stack_at_ip
            .get(ip)
            .and_then(Option::as_ref)
            .and_then(|stack| stack.last())
    };
    for (ip, instruction) in function.code.iter().enumerate() {
        let Some(stack) = states.stack_at_ip.get(ip).and_then(Option::as_ref) else {
            continue;
        };
        let op = &instruction.op;
        if let Some(update) = updates.get(&ip) {
            let values = match &update.change {
                PathChange::Put(slot) => std::slice::from_ref(slot),
                PathChange::Update(_, slots) => slots,
            };
            for slot in values {
                let ty = states.locals_at_ip[ip]
                    .as_ref()
                    .and_then(|locals| locals.get(*slot))
                    .and_then(Option::as_ref);
                if ty.is_some_and(|ty| changed.copied(ty))
                    && !let_go_after(&flow, ip + 1, *slot)
                    && updated_later(function, updates, update.end, None)
                {
                    return Some(ip);
                }
            }
            continue;
        }
        // A list of a name put in a map that is then changed under its name: the map holds it too.
        let values = match op {
            Op::MapSet => 0..1,
            Op::MakeMap(count) => 0..*count,
            _ => 0..0,
        };
        for entry in values {
            // The value of an entry is above its key.
            let from_top = entry * 2;
            let Some(ty) = stack
                .len()
                .checked_sub(from_top + 1)
                .map(|at| &stack[at])
                .filter(|ty| matches!(ty, Type::List(_)))
            else {
                break;
            };
            if fresh_value(&flow, ip, from_top) {
                continue;
            }
            let types = states.locals_at_ip[ip].as_ref();
            // A map literal marks a list of `Int` or `Bool` it takes as held, and an update
            // that looks at who holds its list (`counted_list_push_local`) then copies it.
            let looks = |op: &Op, slot: usize| {
                matches!(op, Op::MakeMap(_))
                    && matches!(ty, Type::List(item) if matches!(**item, Type::Int | Type::Bool))
                    && match op_of_update(function, slot) {
                        Some(true) => counted_list_set_local(function, functions, slot),
                        Some(false) => {
                            !list_local_is_exclusive_in(function, functions, slot)
                                && counted_list_push_local(function, functions, slot)
                                && followed_list_locals(function, functions).get(slot)
                                    != Some(&true)
                        }
                        None => false,
                    }
            };
            let changes = function.code.iter().any(|instruction| {
                collections::list_update_slot(&instruction.op).is_some_and(|slot| {
                    types
                        .and_then(|types| types.get(slot))
                        .and_then(Option::as_ref)
                        .is_none_or(|held| held == ty)
                        && !looks(op, slot)
                })
            });
            if changes {
                return Some(ip);
            }
        }
        if changed.lists.is_empty() || matches!(op, Op::Load(_) | Op::Store(_) | Op::Pop) {
            continue;
        }
        if matches!(op, Op::Return) {
            continue;
        }
        let Some((pops, pushes)) = stack_effect(op) else {
            if stack.iter().any(|ty| changed.inside(ty)) {
                return Some(ip);
            }
            continue;
        };
        let Some(first) = stack.len().checked_sub(pops) else {
            continue;
        };
        let result = (pushes == 1).then(|| last(ip + 1)).flatten();
        let reads = matches!(
            op,
            Op::Index | Op::GetField(_, _) | Op::Unwrap | Op::GetError | Op::TryResult
        );
        let keeps = match op {
            Op::ListPushLocal(_)
            | Op::ListSetLocal(_)
            | Op::CollectionLocal(_, _)
            | Op::MakeClosure(_, _)
            | Op::CallFn(_) => true,
            _ => !reads && result.is_some_and(|ty| changed.inside(ty)),
        };
        if keeps {
            for (operand, ty) in stack[first..].iter().enumerate() {
                if changed.copied(ty)
                    && !fresh_value(&flow, ip, pops - 1 - operand)
                    && !(collections::joins_rows(op, operand)
                        && operand_producer(&flow, ip, pops - 1 - operand)
                            .is_some_and(|producer| made_here(&flow, producer, &made)))
                    && updated_later(function, updates, ip + 1, None)
                {
                    return Some(ip);
                }
            }
        }
        let read_out = result.is_some_and(|ty| changed.copied(ty))
            && match op {
                Op::Call(target, _) => !function_returns_fresh_lists(functions, *target),
                Op::CallFn(_) => true,
                Op::Index => !made_here(&flow, ip, &made),
                Op::Collection(function) => !matches!(function, CollectionFunction::IntMapKeys),
                _ => reads,
            };
        if read_out {
            let later = match result_consumer(&flow, ip) {
                Some((consumer, _)) => match function.code[consumer].op {
                    Op::Store(slot) => updated_later(function, updates, consumer + 1, Some(slot)),
                    // What it gives back is asked about there.
                    _ => false,
                },
                None => updated_later(function, updates, ip + 1, None),
            };
            if later {
                return Some(ip);
            }
        }
    }
    None
}

/// Whether an update inside a map can run after `from`, before a store gives `slot` something
/// else.
fn updated_later(
    function: &Function,
    updates: &PathUpdates,
    from: usize,
    slot: Option<usize>,
) -> bool {
    let mut seen = vec![false; function.code.len()];
    let mut pending = vec![from];
    while let Some(at) = pending.pop() {
        let Some(instruction) = function.code.get(at) else {
            continue;
        };
        if std::mem::replace(&mut seen[at], true) {
            continue;
        }
        if updates.contains_key(&at) {
            return true;
        }
        match &instruction.op {
            Op::Return => {}
            Op::Store(stored) if Some(*stored) == slot => {}
            Op::Jump(target) => pending.push(*target),
            Op::JumpIfFalse(target) => pending.extend([*target, at + 1]),
            _ => pending.push(at + 1),
        }
    }
    false
}

/// Whether the local `slot` only ever holds values made for it, and is cleared in the straight
/// line of code that starts at `from`: what is read from it there has no other holder after.
fn let_go_after(flow: &ListFlow<'_>, from: usize, slot: usize) -> bool {
    let code = &flow.function.code;
    let mut cleared = false;
    for at in from..code.len() {
        if flow.jump_targets.get(at).copied().unwrap_or(true)
            || matches!(code[at].op, Op::Jump(_) | Op::JumpIfFalse(_) | Op::Return)
        {
            break;
        }
        if matches!(&code[at].op, Op::Const(Value::Unit))
            && matches!(code.get(at + 1).map(|next| &next.op), Some(Op::Store(stored)) if *stored == slot)
        {
            cleared = true;
            break;
        }
    }
    cleared
        && slot >= flow.function.parameters.len()
        && code.iter().enumerate().all(|(at, instruction)| {
            !matches!(instruction.op, Op::Store(stored) if stored == slot)
                || operand_producer(flow, at, 0).is_some_and(|producer| {
                    matches!(code[producer].op, Op::Const(Value::Unit))
                        || makes_value(flow, producer)
                })
        })
}

fn makes_value(flow: &ListFlow<'_>, producer: usize) -> bool {
    match &flow.function.code[producer].op {
        Op::MakeList(_)
        | Op::MakeTypedList(_)
        | Op::MakeRecord(_, _)
        | Op::MakeMap(_)
        | Op::MakeSome
        | Op::MakeNone
        | Op::MakeOk
        | Op::MakeErr
        | Op::MapKeys
        | Op::TextChars
        | Op::TextSplit => true,
        Op::Call(target, _) => function_returns_fresh_lists(flow.functions, *target),
        _ => false,
    }
}

/// Whether what the instruction at `producer` leaves is a list the function made, or one read out
/// of such a list, under any of its own names (`made`): no map holds it, as one a map is given is
/// made for the map or found there.
fn made_here(flow: &ListFlow<'_>, producer: usize, made: &[bool]) -> bool {
    match flow.function.code[producer].op {
        Op::Constant(_) | Op::Const(Value::Unit) => true,
        Op::Index => operand_producer(flow, producer, 1)
            .is_some_and(|container| made_here(flow, container, made)),
        Op::Load(slot) | Op::CollectionLocal(CollectionFunction::TakeItem, slot) => {
            made.get(slot) == Some(&true)
        }
        Op::MakeMap(_) => false,
        _ => makes_value(flow, producer),
    }
}

/// The locals that only ever hold what `made_here` says the function made.
fn locals_made_here(flow: &ListFlow<'_>) -> Vec<bool> {
    let function = flow.function;
    let mut made: Vec<bool> = (0..function.local_count)
        .map(|slot| slot >= function.parameters.len())
        .collect();
    loop {
        let mut changed = false;
        for (at, instruction) in function.code.iter().enumerate() {
            let Op::Store(slot) = instruction.op else {
                continue;
            };
            if made[slot]
                && !operand_producer(flow, at, 0)
                    .is_some_and(|producer| made_here(flow, producer, &made))
            {
                made[slot] = false;
                changed = true;
            }
        }
        if !changed {
            return made;
        }
    }
}

/// Whether an operand was made for the instruction that takes it.
pub(super) fn fresh_value(flow: &ListFlow<'_>, ip: usize, from_top: usize) -> bool {
    operand_producer(flow, ip, from_top).is_some_and(|producer| {
        match flow.function.code[producer].op {
            Op::Load(slot) => let_go_after(flow, producer + 1, slot),
            _ => makes_value(flow, producer),
        }
    })
}
