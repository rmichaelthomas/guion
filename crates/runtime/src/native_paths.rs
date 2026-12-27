//! Updates inside a map run by machine code in one step (see `native_backend::paths`).
//!
//! The arena holds a map as the interpreter's value, so the update is made on that value: first it
//! is looked through without changing anything, which finds what the interpreter would copy and
//! charge and whether it would fail, and only then made. Where it would fail, nothing is changed
//! and the interpreter runs the function, and reports it.

use super::*;
#[cfg(feature = "jit")]
use native_backend::paths::{PathChange, PathOperand, PathStep, PathUpdate};

/// How machine code holds an operand.
#[derive(Debug)]
enum OperandKind {
    Int,
    Float,
    Bool,
    /// A record of words, by its place in the program's records.
    Words(usize),
    Handle(Type),
}

impl OperandKind {
    /// The kind of list that holds such items as the words machine code has them in.
    fn list_kind(&self) -> Option<i64> {
        match self {
            Self::Int => Some(NATIVE_LIST_INT_KIND),
            Self::Float => Some(NATIVE_LIST_FLOAT_KIND),
            Self::Bool => Some(NATIVE_LIST_BOOL_KIND),
            Self::Handle(Type::Text) => Some(NATIVE_LIST_HANDLE_KIND),
            Self::Words(_) | Self::Handle(_) => None,
        }
    }
}

#[derive(Debug)]
enum PlanStep {
    Key(SharedText),
    KeyIn(usize),
    Index(usize),
    IndexIn(usize),
    Field(usize),
}

#[derive(Debug)]
enum PlanChange {
    Put(usize),
    Push(usize),
    Collection(guion_model::CollectionFunction, Vec<usize>),
}

/// One update inside a map as machine code hands it over: the words are the map, the operands,
/// the names that may hold the map and the other names that may hold something in it.
#[derive(Debug)]
pub(crate) struct PathPlan {
    steps: Vec<PlanStep>,
    change: PlanChange,
    operands: Vec<OperandKind>,
    /// How many of the names may hold the map itself.
    roots: usize,
    /// `VALUE_MAY_BE_HELD` and `VALUE_MAY_BE_CONSTANT`.
    unseen: i64,
    /// For what each step starts from, and what the last leads to: the number of its type where
    /// it is a list machine code may have made a copy of its own of, or -1.
    lists: Vec<i64>,
    span: Span,
}

impl PathPlan {
    #[cfg(feature = "jit")]
    pub(crate) fn new(
        update: &PathUpdate,
        root: &Type,
        operands: &[Type],
        roots: usize,
        unseen: i64,
        span: Span,
        records: &[guion_model::RecordDefinition],
    ) -> Option<Box<Self>> {
        let locals = update.locals();
        let word = |slot: &usize| locals.iter().position(|local| local == slot);
        let types = native_backend::paths::path_types(update, root, records)?;
        let mut steps = Vec::with_capacity(update.steps.len());
        for (step, from) in update.steps.iter().zip(&types) {
            steps.push(match (step, from) {
                (PathStep::Field(field), Type::Record(_)) => PlanStep::Field(*field),
                (PathStep::Item(PathOperand::Literal(Value::Text(key))), Type::Map(_)) => {
                    PlanStep::Key(SharedText::clone(key))
                }
                (PathStep::Item(PathOperand::Local(slot)), Type::Map(_)) => {
                    PlanStep::KeyIn(word(slot)?)
                }
                (PathStep::Item(PathOperand::Literal(Value::Int(at))), Type::List(_)) => {
                    PlanStep::Index(at.to_usize()?)
                }
                (PathStep::Item(PathOperand::Local(slot)), Type::List(_)) => {
                    PlanStep::IndexIn(word(slot)?)
                }
                _ => return None,
            });
        }
        let change = match &update.change {
            PathChange::Put(slot) => PlanChange::Put(word(slot)?),
            PathChange::Update(Op::ListPushLocal(_), slots) => {
                PlanChange::Push(word(slots.first()?)?)
            }
            PathChange::Update(Op::CollectionLocal(function, _), slots) => PlanChange::Collection(
                *function,
                slots.iter().map(word).collect::<Option<Vec<_>>>()?,
            ),
            PathChange::Update(_, _) => return None,
        };
        let operands = operands
            .iter()
            .map(|ty| {
                Some(match ty {
                    Type::Int => OperandKind::Int,
                    Type::Float64 => OperandKind::Float,
                    Type::Bool => OperandKind::Bool,
                    Type::Fn(_, _) | Type::Unit => return None,
                    Type::Record(name) => {
                        let index = records.iter().position(|record| record.name == *name)?;
                        if native_record_has_native_layout(&records[index], records) {
                            OperandKind::Words(index)
                        } else {
                            OperandKind::Handle(ty.clone())
                        }
                    }
                    ty => OperandKind::Handle(ty.clone()),
                })
            })
            .collect::<Option<Vec<_>>>()?;
        let lists = types
            .iter()
            .map(|ty| match ty {
                Type::List(_) => intern_type(ty),
                _ => -1,
            })
            .collect();
        Some(Box::new(Self {
            steps,
            change,
            operands,
            roots,
            unseen,
            lists,
            span,
        }))
    }
}

/// A step with its key or index read.
enum At {
    Key(SharedText),
    Index(usize),
    Field(usize),
}

/// What looking through an update found.
#[derive(Default)]
struct Found {
    /// What the interpreter charges for it, but for what a function of a collection charges.
    bytes: usize,
    /// Bit `k`: the interpreter copies what step `k` starts from. Where it does not, whatever else
    /// holds it is dead.
    shared: u32,
}

/// The update inside the map `words[0]` that `plan` names: the map the local holds from then on,
/// or 0 when the interpreter must run the function.
///
/// SAFETY: machine code passes the arena of the running call, a plan its code keeps, and `count`
/// words.
pub(crate) unsafe extern "C" fn native_update_path(
    arena: *mut NativeListArena,
    plan: *const PathPlan,
    words: *const i64,
    count: i64,
) -> i64 {
    let Ok(count) = usize::try_from(count) else {
        return 0;
    };
    if arena.is_null() || plan.is_null() || words.is_null() {
        return 0;
    }
    // SAFETY: as above.
    let (arena, plan, words) = unsafe {
        (
            &mut *arena,
            &*plan,
            std::slice::from_raw_parts(words, count),
        )
    };
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        arena.update_path(plan, words)
    }))
    .ok()
    .flatten()
    .unwrap_or(0)
}

/// The list of type `ty` under `key` in `map`, as the copy of it machine code made when it was
/// read before, or 0 where there is none (and the general way reads it, or reports the error).
/// Nothing is charged for reading a list.
///
/// SAFETY: machine code passes the arena of the running call.
pub(crate) unsafe extern "C" fn native_map_list(
    arena: *mut NativeListArena,
    map: i64,
    key: i64,
    ty: i64,
) -> i64 {
    if arena.is_null() {
        return 0;
    }
    // SAFETY: as above.
    let arena = unsafe { &*arena };
    let known = || {
        if arena.adopted_storage.is_empty() {
            return None;
        }
        let (Value::Map(entries), Value::Text(key)) =
            (arena.value_or_constant(map)?, arena.value_or_constant(key)?)
        else {
            return None;
        };
        let value = entries.get(key.as_ref())?;
        let adopted = arena.adopted_storage.get(&(list_storage(value)?, ty))?;
        let place = usize::try_from(adopted.holder.checked_sub(1)?).ok()?;
        same_value(arena.values.get(place)?, value).then_some(adopted.list)
    };
    known().unwrap_or(0)
}

/// What `native_map_item` reads of the value under a key: an item of a list, how many items it
/// has, or a field of a record.
pub(crate) const MAP_READ_ITEM: i64 = 0;
pub(crate) const MAP_READ_LENGTH: i64 = 1;
pub(crate) const MAP_READ_FIELD: i64 = 2;

/// A number read of the value under `key` in `map` (`read`, one of `MAP_READ_*`), written to
/// `output`. 0 where the key or the item is not there, or it is no number machine code can hold:
/// the interpreter then runs the function.
///
/// SAFETY: machine code passes the arena of the running call and room for one word.
pub(crate) unsafe extern "C" fn native_map_item(
    arena: *mut NativeListArena,
    map: i64,
    key: i64,
    index: i64,
    read: i64,
    output: *mut i64,
) -> i64 {
    if arena.is_null() || output.is_null() {
        return 0;
    }
    // SAFETY: as above.
    let arena = unsafe { &mut *arena };
    let number = |value: &Value| match value {
        Value::Int(number) => number.to_i64(),
        Value::Bool(truth) => Some(i64::from(*truth)),
        Value::Float64(number) => Some(number.get().to_bits() as i64),
        _ => None,
    };
    let mut word = || {
        let (Value::Map(entries), Value::Text(key)) =
            (arena.value_or_constant(map)?, arena.value_or_constant(key)?)
        else {
            return None;
        };
        let list = entries.get(key.as_ref())?;
        if read == MAP_READ_LENGTH {
            return match list {
                Value::List(items) => i64::try_from(items.len()).ok(),
                Value::Float64List(items) => i64::try_from(items.len()).ok(),
                _ => None,
            };
        }
        let index = usize::try_from(index).ok()?;
        match list {
            Value::List(items) => number(items.get(index)?),
            // The interpreter reads a copy of the record out of the map.
            Value::Record(_, fields) if read == MAP_READ_FIELD => {
                let word = number(fields.get(index)?)?;
                let bytes = guion_vm_core::cloned_value_allocation(list);
                arena.charge(bytes).then_some(word)
            }
            Value::Float64List(items) => Some(items.get(index)?.get().to_bits() as i64),
            _ => None,
        }
    };
    match word() {
        Some(word) => {
            // SAFETY: as above.
            unsafe { output.write(word) };
            1
        }
        None => 0,
    }
}

/// What `native_lists_equal` answers; 0 is for the interpreter to find out.
pub(crate) const LISTS_ARE_EQUAL: i64 = 1;
pub(crate) const LISTS_DIFFER: i64 = 2;

/// `ty` for a list of whole numbers or truths, of floats, and of text; other lists are named by
/// their interned type.
pub(crate) const LISTS_OF_WORDS: i64 = -1;
pub(crate) const LISTS_OF_FLOATS: i64 = -2;
pub(crate) const LISTS_OF_TEXT: i64 = -3;

/// `left == right` for two lists of the type `ty` names.
///
/// SAFETY: machine code passes the arena of the running call and two lists of that type.
pub(crate) unsafe extern "C" fn native_lists_equal(
    arena: *mut NativeListArena,
    left: i64,
    right: i64,
    ty: i64,
) -> i64 {
    if arena.is_null() || left == 0 || right == 0 {
        return 0;
    }
    // SAFETY: as above.
    let answer = unsafe {
        let arena = &*arena;
        match ty {
            LISTS_OF_WORDS => arena.lists_equal(left, right, &Type::Int),
            LISTS_OF_FLOATS => arena.lists_equal(left, right, &Type::Float64),
            LISTS_OF_TEXT => arena.lists_equal(left, right, &Type::Text),
            ty => native_arena::interned_type(ty).and_then(|ty| match ty {
                Type::List(item) => arena.lists_equal(left, right, &item),
                _ => None,
            }),
        }
    };
    match answer {
        Some(true) => LISTS_ARE_EQUAL,
        Some(false) => LISTS_DIFFER,
        None => 0,
    }
}

impl NativeListArena {
    /// Whether two lists of `item` hold equal items, as the interpreter compares them.
    ///
    /// SAFETY: `left` and `right` are descriptors of such lists the arena or the program holds.
    unsafe fn lists_equal(&self, left: i64, right: i64, item: &Type) -> Option<bool> {
        if left == right {
            return Some(true);
        }
        // SAFETY: every kind of list has its length and its words at the same places, and its
        // data holds that many words while the arena lives.
        let words = |list: i64| unsafe {
            let header = row_header(list);
            if header.len == 0 {
                &[][..]
            } else {
                std::slice::from_raw_parts(header.data.cast_const(), header.len)
            }
        };
        let (left, right): (&[i64], &[i64]) = (words(left), words(right));
        if left.len() != right.len() {
            return Some(false);
        }
        let mut pairs = left.iter().zip(right);
        match item {
            Type::Int | Type::Bool => Some(left == right),
            // As numbers: zero equals its negative.
            Type::Float64 => Some(pairs.all(|(left, right)| {
                f64::from_bits(*left as u64) == f64::from_bits(*right as u64)
            })),
            item => {
                for (left, right) in pairs {
                    // SAFETY: the items of a list of lists are descriptors of lists.
                    let equal = match item {
                        Type::List(inner) => unsafe { self.lists_equal(*left, *right, inner) },
                        item => self.items_equal(*left, *right, item),
                    };
                    if !equal? {
                        return Some(false);
                    }
                }
                Some(true)
            }
        }
    }

    fn items_equal(&self, left: i64, right: i64, item: &Type) -> Option<bool> {
        if left == right {
            return Some(true);
        }
        if let (Some(left), Some(right)) =
            (self.value_or_constant(left), self.value_or_constant(right))
        {
            return Some(left == right);
        }
        Some(
            self.materialize_native_typed(left, item)?
                == self.materialize_native_typed(right, item)?,
        )
    }
}

/// `value` with storage of its own, with the room it has: what else holds it is dead, and the
/// interpreter would have changed it where it is.
fn unshare(value: &mut Value) {
    if holders(value) == 1 {
        return;
    }
    match value {
        Value::List(items) => {
            let mut own = Vec::with_capacity(items.capacity());
            own.extend(items.iter().cloned());
            *items = Shared::new(own);
        }
        Value::Float64List(items) => {
            let mut own = Vec::with_capacity(items.capacity());
            own.extend_from_slice(items);
            *items = Shared::new(own);
        }
        value => *value = copied_value(value),
    }
}

/// How many times `value` is or holds `target`, up to two.
fn times_held(value: &Value, target: &Value, looked_at: &mut usize) -> usize {
    if same_value(value, target) {
        return 1;
    }
    let mut times = 0;
    let mut add = |inner: &Value| {
        // Most items hold nothing the target could be.
        if times < 2 && holds_value(inner, target, looked_at) {
            times += times_held(inner, target, looked_at);
        }
        times < 2
    };
    match value {
        Value::Map(entries) => {
            entries.iter_unordered().all(|(_, inner)| add(inner));
        }
        Value::Record(_, items) | Value::List(items) => {
            items.iter().all(&mut add);
        }
        Value::OptionSome(inner) | Value::ResultOk(inner) | Value::ResultErr(inner) => {
            add(inner);
        }
        _ => {}
    }
    times
}

impl NativeListArena {
    fn value_or_constant(&self, handle: i64) -> Option<&Value> {
        self.constant_value(handle).or_else(|| self.value(handle))
    }

    /// The update of a number in a list of a map, where the interpreter changes both where they
    /// are, made with one look at each. `None` where it is anything else, with nothing changed.
    fn put_number(&mut self, plan: &PathPlan, words: &[i64], map: &mut Value) -> Option<()> {
        let ([key @ (PlanStep::Key(_) | PlanStep::KeyIn(_)), index], PlanChange::Put(operand)) =
            (plan.steps.as_slice(), &plan.change)
        else {
            return None;
        };
        let word = *words.get(1 + operand)?;
        let kind = plan.operands.get(*operand)?;
        let value = match kind {
            OperandKind::Int => {
                let value = BigInt::from_i64(word);
                let digits = self.runtime_context.as_ref()?.limits.max_integer_digits;
                if digits < 19 && value.exceeds_digits(digits) {
                    return None;
                }
                Value::Int(value)
            }
            OperandKind::Float => Value::Float64(Float64::new(f64::from_bits(word as u64))?),
            _ => return None,
        };
        let at = match index {
            PlanStep::Index(at) => *at,
            PlanStep::IndexIn(at) => usize::try_from(*words.get(1 + at)?).ok()?,
            _ => return None,
        };
        let key = match key {
            PlanStep::Key(key) => key,
            PlanStep::KeyIn(at) => match self.value_or_constant(*words.get(1 + at)?)? {
                Value::Text(key) => key,
                _ => return None,
            },
            _ => return None,
        };
        let Value::Map(entries) = map else {
            return None;
        };
        let list = Shared::get_mut(entries)?.get_mut(key.as_ref())?;
        let adopted = if self.adopted_storage.is_empty() {
            None
        } else {
            self.adopted_storage
                .get(&(list_storage(list)?, *plan.lists.get(1)?))
                .copied()
        };
        let mut place = None;
        if holders(list) > 1 {
            // Held by the arena too, with the copy machine code reads.
            let held = usize::try_from(adopted?.holder.checked_sub(1)?).ok()?;
            if holders(list) > 2 || !same_value(self.values.get(held)?, list) {
                return None;
            }
            place = Some(held);
        } else if adopted.is_some() {
            return None;
        }
        let inside = match (&*list, &value) {
            (Value::List(items), _) => at < items.len(),
            (Value::Float64List(items), Value::Float64(_)) => at < items.len(),
            _ => false,
        };
        if !inside {
            return None;
        }
        if let Some(place) = place {
            self.values[place] = Value::Unit;
        }
        match (&mut *list, value) {
            (Value::List(items), value) => Shared::make_mut(items)[at] = value,
            (Value::Float64List(items), Value::Float64(value)) => {
                Shared::make_mut(items)[at] = value;
            }
            _ => return None,
        }
        if let (Some(place), Some(adopted)) = (place, adopted) {
            self.values[place] = list.clone();
            // SAFETY: as in `put_in_copy`.
            unsafe { row_header(adopted.list).data.add(at).write(word) };
        }
        self.record_list_set_operation();
        Some(())
    }

    fn path_operand(&self, plan: &PathPlan, words: &[i64], at: usize) -> Option<Value> {
        let word = *words.get(1 + at)?;
        match plan.operands.get(at)? {
            OperandKind::Int => Some(Value::Int(BigInt::from_i64(word))),
            OperandKind::Float => Some(Value::Float64(Float64::new(f64::from_bits(word as u64))?)),
            OperandKind::Bool => Some(Value::Bool(word != 0)),
            OperandKind::Words(record) => self.materialize_native_record_pointer(word, *record),
            OperandKind::Handle(ty) => match self.constant_value(word) {
                Some(value) => Some(value.clone()),
                None => self.materialize_native_typed(word, ty),
            },
        }
    }

    fn update_path(&mut self, plan: &PathPlan, words: &[i64]) -> Option<i64> {
        let runtime = self.runtime_context.detached()?;
        let root = *words.first()?;
        let names = words.get(1 + plan.operands.len()..)?;
        self.count_value_update()?;
        let held = names[..plan.roots]
            .iter()
            .any(|name| self.container_holds(*name, root));
        let own = usize::try_from(root.checked_sub(1)?)
            .ok()
            .filter(|place| !held && self.values.get(*place).is_some_and(|map| holders(map) == 1));
        if let Some(place) = own {
            let mut map = std::mem::replace(&mut self.values[place], Value::Unit);
            let done = self.put_number(plan, words, &mut map);
            self.values[place] = map;
            if done.is_some() {
                return Some(root);
            }
        }
        let mut steps = Vec::with_capacity(plan.steps.len());
        for step in &plan.steps {
            steps.push(match step {
                PlanStep::Key(key) => At::Key(SharedText::clone(key)),
                PlanStep::KeyIn(at) => match self.path_operand(plan, words, *at)? {
                    Value::Text(key) => At::Key(key),
                    _ => return None,
                },
                PlanStep::Index(at) => At::Index(*at),
                PlanStep::IndexIn(at) => At::Index(usize::try_from(*words.get(1 + at)?).ok()?),
                PlanStep::Field(at) => At::Field(*at),
            });
        }
        let value = match &plan.change {
            PlanChange::Put(at) | PlanChange::Push(at) => {
                Some(self.path_operand(plan, words, *at)?)
            }
            PlanChange::Collection(_, _) => None,
        };
        if value.as_ref().is_some_and(|value| {
            guion_vm_core::stored_limit_error(value, &runtime.limits, plan.span).is_some()
        }) {
            return None;
        }

        let found = plan.unseen | if held { VALUE_HELD } else { 0 };
        let Some(sole) = self.value_is_sole(root, found) else {
            self.decline_persists = true;
            return None;
        };
        let place = usize::try_from(root.checked_sub(1)?)
            .ok()
            .filter(|place| sole && *place < self.values.len());
        // Taken out of the arena while it is changed, unless something else holds it.
        let mut map = match place {
            Some(place) => std::mem::replace(&mut self.values[place], Value::Unit),
            None => match self.constant_value(root) {
                Some(value) => value.clone(),
                None => self.value(root)?.clone(),
            },
        };
        let looked = self.look_through(plan, &steps, names, &map, value.as_ref(), place.is_some());
        let looked = looked.filter(|found| self.charge(found.bytes));
        let done = looked.and_then(|found| {
            let mut change = Change {
                plan,
                steps: &steps,
                words,
                value,
                shared: found.shared,
                runtime,
            };
            self.make_change(&mut change, 0, &mut map, None)
        });
        if let Some(place) = place {
            self.values[place] = map;
            return done.map(|_| root);
        }
        done?;
        if let Value::Map(entries) = &map {
            self.count_row_copy(entries.len().saturating_mul(6));
        }
        self.store_value(map)
    }

    /// Whether the interpreter would find `value`, which `map` holds at the place an update goes
    /// through, held by something else too. `None` when that cannot be told.
    fn held_elsewhere(
        &mut self,
        plan: &PathPlan,
        names: &[i64],
        map: &Value,
        value: &Value,
        level: usize,
    ) -> Option<bool> {
        if holders(value) == 1 {
            return Some(false);
        }
        // The entry of the arena that goes with a native list made from it is no name either.
        let known = 1 + usize::from(self.adopted_from(plan, level, value).is_some());
        if holders(value) <= known {
            return Some(false);
        }
        let mut looked_at = 0;
        let mut held = names
            .iter()
            .any(|name| self.name_holds(*name, 0, value, &mut looked_at));
        if !held && plan.unseen & VALUE_MAY_BE_CONSTANT != 0 {
            held = self.constants.as_ref().is_some_and(|constants| {
                constants
                    .all_values()
                    .any(|constant| holds_value(constant, value, &mut looked_at))
            });
        }
        if !held && plan.unseen & VALUE_MAY_BE_HELD != 0 {
            self.decline_persists = true;
            return None;
        }
        if !held {
            // What the arena has of it by itself is dead: no name has it.
            self.forget_lists_of(value);
            self.forget_dead_holders(value, known, 0);
            held = holders(value) > known && times_held(map, value, &mut looked_at) > 1;
        }
        self.holders_searched = self.holders_searched.saturating_add(looked_at);
        Some(held)
    }

    /// The place of the arena's own hold on `value`, a list step `level` starts from, when there
    /// is a native list made from it.
    fn adopted_from(&self, plan: &PathPlan, level: usize, value: &Value) -> Option<usize> {
        let ty = *plan.lists.get(level)?;
        if ty < 0 || self.adopted_storage.is_empty() {
            return None;
        }
        let adopted = self.adopted_storage.get(&(list_storage(value)?, ty))?;
        let place = usize::try_from(adopted.holder.checked_sub(1)?).ok()?;
        same_value(self.values.get(place)?, value).then_some(place)
    }

    /// Lets go of the native list made from a list a record's field holds.
    fn forget_lists_of(&mut self, value: &Value) {
        self.scalar_field_lists
            .retain(|shared| !crate::native_arena::same_list(&shared.held, value));
        if let Value::List(items) = value {
            if let Some(at) = self
                .field_lists
                .iter()
                .rposition(|(held, _, _, _)| Shared::ptr_eq(held, items))
            {
                self.field_lists.remove(at);
            }
        }
    }

    /// Goes through the update without making it. `None` where the interpreter would fail, or
    /// what it would copy cannot be told.
    fn look_through(
        &mut self,
        plan: &PathPlan,
        steps: &[At],
        names: &[i64],
        map: &Value,
        value: Option<&Value>,
        sole: bool,
    ) -> Option<Found> {
        use guion_vm_core::{
            cloned_value_allocation, list_bytes, map_clone_allocation, map_copy_bytes,
        };
        let limits = self.runtime_context.detached()?;
        let limits = &limits.limits;
        let mut found = Found::default();
        let mut add = |bytes: usize| found.bytes = found.bytes.saturating_add(bytes);
        let mut shared_levels = 0_u32;
        let mut current = map;
        // What a copied value holds, the original holds too.
        let mut copied = !sole;
        for (level, step) in steps.iter().enumerate() {
            let shared = if level == 0 || copied {
                copied
            } else {
                self.held_elsewhere(plan, names, map, current, level)?
            };
            shared_levels |= u32::from(shared) << level;
            let put = value
                .filter(|_| level + 1 == steps.len() && matches!(plan.change, PlanChange::Put(_)));
            let next = match (current, step) {
                (Value::Map(entries), At::Key(key)) => {
                    let next = entries.get(key.as_ref());
                    if let Some(value) = put {
                        if key.len() > limits.max_text_bytes
                            || (next.is_none() && entries.len() >= limits.max_collection_items)
                        {
                            return None;
                        }
                        if shared {
                            add(map_clone_allocation(entries, Some(key.as_ref()), value));
                        } else if next.is_none() {
                            add(size_of::<(String, Value)>().saturating_add(key.len()));
                        }
                        break;
                    }
                    if shared {
                        add(map_copy_bytes(entries));
                    }
                    next?
                }
                (Value::List(items), At::Index(at)) => {
                    let next = items.get(*at)?;
                    if shared {
                        add(list_bytes(false, items.len()));
                    }
                    if put.is_some() {
                        break;
                    }
                    next
                }
                (Value::Float64List(items), At::Index(at)) => {
                    if *at >= items.len() || !matches!(put, Some(Value::Float64(_))) {
                        return None;
                    }
                    if shared {
                        add(list_bytes(true, items.len()));
                    }
                    break;
                }
                // Every field is read into a local, and the record is made again from them.
                (Value::Record(name, fields), At::Field(at)) => {
                    let next = fields.get(*at)?;
                    let read = size_of::<String>().saturating_add(name.len());
                    add(read.saturating_mul(fields.len()));
                    for (index, field) in fields.iter().enumerate() {
                        let bytes = cloned_value_allocation(field);
                        add(bytes);
                        add(match put {
                            Some(value) if index == *at => cloned_value_allocation(value),
                            _ => bytes,
                        });
                    }
                    let made = size_of::<Vec<Value>>()
                        .saturating_add(fields.len().saturating_mul(size_of::<Value>()))
                        .saturating_add(name.len());
                    add(made);
                    self.record_record_charge(made);
                    if put.is_some() {
                        break;
                    }
                    next
                }
                _ => return None,
            };
            // The local that holds the item is read to put it back.
            if !matches!(step, At::Field(_)) {
                add(cloned_value_allocation(next));
            }
            copied |= shared;
            current = next;
        }
        if !matches!(plan.change, PlanChange::Put(_)) {
            let shared = copied || self.held_elsewhere(plan, names, map, current, steps.len())?;
            shared_levels |= u32::from(shared) << steps.len();
            if matches!(plan.change, PlanChange::Push(_)) {
                let (len, capacity, floats) = match current {
                    Value::List(items) => (items.len(), items.capacity(), false),
                    Value::Float64List(items) if matches!(value, Some(Value::Float64(_))) => {
                        (items.len(), items.capacity(), true)
                    }
                    _ => return None,
                };
                if len >= limits.max_collection_items {
                    return None;
                }
                if shared || capacity == len {
                    let grown = capacity.saturating_mul(2).max(len.saturating_add(1)).max(4);
                    add(list_bytes(floats, grown));
                }
            }
        }
        found.shared = shared_levels;
        Some(found)
    }

    /// Makes the rest of the update `look_through` went through, from step `level`, which starts
    /// from `current`. `native` is the copy of `current` machine code reads, when there is one.
    /// Returns whether that copy was changed in the same way.
    fn make_change(
        &mut self,
        change: &mut Change<'_>,
        level: usize,
        current: &mut Value,
        native: Option<i64>,
    ) -> Option<bool> {
        let plan = change.plan;
        let adopted = self.start_change(plan, level, current, change.shared & (1 << level) != 0);
        let own = native.is_none().then_some(adopted).flatten();
        let native = native.or(own.map(|own| own.list));
        let kept = match change.steps.get(level) {
            Some(step) => {
                let put =
                    level + 1 == change.steps.len() && matches!(plan.change, PlanChange::Put(_));
                match (&mut *current, step) {
                    (Value::Map(entries), At::Key(key)) => {
                        let entries = Shared::make_mut(entries);
                        if put {
                            let value = change.value.take()?;
                            match entries.get_mut(key.as_ref()) {
                                Some(item) => *item = value,
                                None => {
                                    entries.insert(SharedText::clone(key), value);
                                }
                            }
                        } else {
                            self.make_change(
                                change,
                                level + 1,
                                entries.get_mut(key.as_ref())?,
                                None,
                            )?;
                        }
                        true
                    }
                    (Value::List(items), At::Index(at)) => {
                        if put {
                            self.record_list_set_operation();
                        }
                        let item = Shared::make_mut(items).get_mut(*at)?;
                        if put {
                            *item = change.value.take()?;
                            native.is_none_or(|list| self.put_in_copy(change, list, *at))
                        } else {
                            // SAFETY: a copy has as many items as the list.
                            let row = native
                                .and_then(|list| self.handle_list(list))
                                .map(|list| unsafe { *list.data.add(*at) });
                            self.make_change(change, level + 1, item, row)?
                        }
                    }
                    (Value::Float64List(items), At::Index(at)) => {
                        let Some(Value::Float64(value)) = change.value else {
                            return None;
                        };
                        self.record_list_set_operation();
                        *Shared::make_mut(items).get_mut(*at)? = value;
                        native.is_none_or(|list| self.put_in_copy(change, list, *at))
                    }
                    (Value::Record(_, fields), At::Field(at)) => {
                        let field = Shared::make_mut(fields).get_mut(*at)?;
                        if put {
                            *field = change.value.take()?;
                        } else {
                            self.make_change(change, level + 1, field, None)?;
                        }
                        true
                    }
                    _ => return None,
                }
            }
            None => self.change_whole(change, current, native)?,
        };
        if let Some(own) = own.filter(|_| kept) {
            self.keep_adopted(plan, level, current, own);
        }
        Some(kept)
    }

    /// The change to the whole of what the steps lead to: a push, or a function of a collection.
    fn change_whole(
        &mut self,
        change: &mut Change<'_>,
        current: &mut Value,
        native: Option<i64>,
    ) -> Option<bool> {
        let plan = change.plan;
        match &plan.change {
            PlanChange::Put(_) => None,
            PlanChange::Push(at) => {
                let capacity = match (current, change.value.take()?) {
                    (Value::List(items), value) => {
                        let items = Shared::make_mut(items);
                        items.push(value);
                        items.capacity()
                    }
                    (Value::Float64List(items), Value::Float64(value)) => {
                        let items = Shared::make_mut(items);
                        items.push(value);
                        items.capacity()
                    }
                    _ => return None,
                };
                let Some(list) = native else {
                    return Some(true);
                };
                let (Some(kind), Some(word)) = (
                    plan.operands.get(*at).and_then(OperandKind::list_kind),
                    change.words.get(1 + at),
                ) else {
                    return Some(false);
                };
                // SAFETY: `list` is a copy the arena made, of items of this kind. Its next push is
                // charged by the room it has, which must be the interpreter's.
                Some(unsafe {
                    native_list_append_in_place(self, list, kind, *word).is_some()
                        && native_list_header(self, list, kind)
                            .is_some_and(|header| header.capacity == capacity)
                })
            }
            PlanChange::Collection(function, operands) => {
                let operands = operands
                    .iter()
                    .map(|at| self.path_operand(plan, change.words, *at))
                    .collect::<Option<Vec<_>>>()?;
                let runtime = change.runtime;
                let tally = runtime.budget.begin_tally();
                let outcome = guion_vm_core::update_collection(
                    *function,
                    current,
                    operands,
                    &runtime.limits,
                    &runtime.budget,
                    plan.span,
                );
                let charged = tally.charged();
                drop(tally);
                self.charged_bytes = self.charged_bytes.saturating_add(charged);
                if let Err(error) = outcome {
                    // Part of it may be done, so it is raised here and not run again.
                    self.host_error = Some(error);
                    return None;
                }
                Some(false)
            }
        }
    }

    /// Puts the value of the update in the copy machine code reads.
    fn put_in_copy(&mut self, change: &Change<'_>, list: i64, at: usize) -> bool {
        let PlanChange::Put(operand) = change.plan.change else {
            return false;
        };
        let kind = change
            .plan
            .operands
            .get(operand)
            .and_then(OperandKind::list_kind);
        let (Some(_), Some(word)) = (kind, change.words.get(1 + operand)) else {
            return false;
        };
        // SAFETY: every kind of list descriptor has its items at the same place, the copy has as
        // many as the list, and it is the arena's own.
        unsafe { row_header(list).data.add(at).write(*word) };
        true
    }

    /// Before what step `level` starts from is changed: gives it storage of its own where what
    /// else holds it is dead (`shared` says that the interpreter copies it), and lets go of the
    /// native list made from it, which is handed back when the change is made where the list is.
    fn start_change(
        &mut self,
        plan: &PathPlan,
        level: usize,
        value: &mut Value,
        shared: bool,
    ) -> Option<native_arena::AdoptedList> {
        let ty = plan.lists.get(level).copied().unwrap_or(-1);
        let key = (ty >= 0 && !self.adopted_storage.is_empty())
            .then(|| list_storage(value))
            .flatten()
            .map(|storage| (storage, ty));
        let adopted = key.and_then(|key| self.adopted_storage.remove(&key));
        let holder = adopted
            .and_then(|adopted| usize::try_from(adopted.holder.checked_sub(1)?).ok())
            .and_then(|place| self.values.get_mut(place))
            .filter(|holder| same_value(holder, value));
        if shared {
            // The list stays as it is, while something holds it, and a copy of it is changed.
            if let (Some(_), Some(key), Some(adopted)) = (holder, key, adopted) {
                self.adopted_storage.insert(key, adopted);
            }
            return None;
        }
        if let Some(holder) = holder {
            *holder = Value::Unit;
        }
        unshare(value);
        adopted
    }

    /// Remembers the native list of a list both of which were changed.
    fn keep_adopted(
        &mut self,
        plan: &PathPlan,
        level: usize,
        value: &Value,
        adopted: native_arena::AdoptedList,
    ) {
        let place = adopted
            .holder
            .checked_sub(1)
            .and_then(|place| usize::try_from(place).ok());
        let (Some(ty), Some(storage), Some(holder)) = (
            plan.lists.get(level),
            list_storage(value),
            place.and_then(|place| self.values.get_mut(place)),
        ) else {
            return;
        };
        // Something the program names is there now.
        if !matches!(holder, Value::Unit) && !same_value(holder, value) {
            return;
        }
        *holder = value.clone();
        self.adopted_storage.insert((storage, *ty), adopted);
    }
}

/// An update being made.
struct Change<'a> {
    plan: &'a PathPlan,
    steps: &'a [At],
    words: &'a [i64],
    value: Option<Value>,
    shared: u32,
    runtime: &'a NativeRuntimeContext,
}

fn list_storage(value: &Value) -> Option<usize> {
    match value {
        Value::List(items) => Some(Shared::as_ptr(items) as usize),
        Value::Float64List(items) => Some(Shared::as_ptr(items) as usize),
        _ => None,
    }
}
