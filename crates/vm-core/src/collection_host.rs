//! The functions behind `Op::Collection` and `Op::CollectionLocal` (artifact format 117):
//! `list_insert`, `list_remove`, `map_remove`, `map_keys` and `map_values`.
//!
//! One implementation serves the native host's interpreter and the browser VM's host. A function
//! that changes a collection does it in place when nothing else holds the value, so
//! `set xs = list_remove(xs, i)` copies nothing but the items it moves; a shared value is copied
//! first and the copy charged to the allocation budget.

use crate::{charge_allocation, stored_limit_error, Budget, HostOpContext, VmLimits};
use guion_model::{
    int_text_order, BigInt, CollectionFunction, Float64, Op, RuntimeError, Shared, SharedText,
    Span, TextMap, Value,
};
use guion_sort::ColdSort as _;
use std::mem::size_of;

/// Runs `Op::Collection` or `Op::CollectionLocal` on the frame in `context`. `Ok(false)` means
/// the instruction is neither and nothing was touched.
pub fn run_collection_instruction(
    context: &mut HostOpContext<'_>,
    limits: &VmLimits,
) -> Result<bool, RuntimeError> {
    let (function, local) = match context.instruction.op {
        Op::Collection(function) => (function, None),
        Op::CollectionLocal(function, slot) => (function, Some(slot)),
        _ => return Ok(false),
    };
    let span = context.instruction.span;
    let taken = function.arity() - usize::from(local.is_some());
    if context.stack.len() < taken {
        return Err(RuntimeError::new(
            "R_STACK_INVALID",
            "verified bytecode stack underflow",
            span,
        ));
    }
    let mut arguments = context.stack.split_off(context.stack.len() - taken);
    let budget = context.budget.as_ref();
    match local {
        Some(slot) => {
            let target = context.locals.get_mut(slot).ok_or_else(|| {
                RuntimeError::new(
                    "R_LOCAL_UNINITIALIZED",
                    "an update targets an uninitialized local",
                    span,
                )
            })?;
            if let Some(value) =
                update_collection(function, target, arguments, limits, budget, span)?
            {
                context.stack.push(value);
            }
        }
        None => {
            let value = if function.updates_local() {
                let mut target = arguments.remove(0);
                match update_collection(function, &mut target, arguments, limits, budget, span)? {
                    Some(value) => value,
                    None => target,
                }
            } else {
                read_collection(function, arguments, limits, budget, span)?
            };
            context.stack.push(value);
        }
    }
    Ok(true)
}

fn type_error(function: CollectionFunction, span: Span) -> RuntimeError {
    RuntimeError::new(
        "R_TYPE_INVALID",
        format!(
            "{} received an operand of the wrong type",
            function.builtin_name()
        ),
        span,
    )
}

fn index_of(
    function: CollectionFunction,
    index: Option<Value>,
    span: Span,
) -> Result<usize, RuntimeError> {
    let Some(Value::Int(index)) = index else {
        return Err(type_error(function, span));
    };
    index.to_usize().ok_or_else(|| {
        RuntimeError::new(
            "R_LIST_INDEX",
            format!(
                "{} index must be a non-negative machine-sized integer",
                function.builtin_name()
            ),
            span,
        )
    })
}

/// The bytes a copy of a list with room for `capacity` items takes.
pub fn list_bytes(floats: bool, capacity: usize) -> usize {
    if floats {
        size_of::<Vec<Float64>>().saturating_add(capacity.saturating_mul(size_of::<Float64>()))
    } else {
        size_of::<Vec<Value>>().saturating_add(capacity.saturating_mul(size_of::<Value>()))
    }
}

/// The bytes a copy of a map takes: its entries. Keys and values are shared with the original.
pub fn map_copy_bytes(map: &TextMap) -> usize {
    TextMap::ACCOUNTED_HEADER_BYTES
        .saturating_add(map.len().saturating_mul(size_of::<(SharedText, Value)>()))
}

/// Changes the collection in `target`. The result, when there is one, is a value for the stack.
pub fn update_collection(
    function: CollectionFunction,
    target: &mut Value,
    mut arguments: Vec<Value>,
    limits: &VmLimits,
    budget: &Budget,
    span: Span,
) -> Result<Option<Value>, RuntimeError> {
    match function {
        CollectionFunction::ListInsert => {
            let value = arguments.pop().ok_or_else(|| type_error(function, span))?;
            let index = index_of(function, arguments.pop(), span)?;
            let Some(length) = target.list_len() else {
                return Err(type_error(function, span));
            };
            if index > length {
                return Err(RuntimeError::new(
                    "R_LIST_INDEX",
                    format!(
                        "list_insert index {index} is out of range for length {length}; it may be 0 to {length}"
                    ),
                    span,
                ));
            }
            if length >= limits.max_collection_items {
                return Err(RuntimeError::new(
                    "R_COLLECTION_LIMIT",
                    "list exceeds the configured item limit",
                    span,
                ));
            }
            if let Some(error) = stored_limit_error(&value, limits, span) {
                return Err(error);
            }
            let grown = |capacity: usize| {
                capacity
                    .saturating_mul(2)
                    .max(length.saturating_add(1))
                    .max(4)
            };
            match target {
                Value::List(items) => {
                    if Shared::strong_count(items) > 1 || items.capacity() == length {
                        charge_allocation(
                            budget,
                            list_bytes(false, grown(items.capacity())),
                            span,
                        )?;
                    }
                    Shared::make_mut(items).insert(index, value);
                }
                Value::Float64List(items) => {
                    let Value::Float64(value) = value else {
                        return Err(type_error(function, span));
                    };
                    if Shared::strong_count(items) > 1 || items.capacity() == length {
                        charge_allocation(budget, list_bytes(true, grown(items.capacity())), span)?;
                    }
                    Shared::make_mut(items).insert(index, value);
                }
                _ => return Err(type_error(function, span)),
            }
            Ok(None)
        }
        CollectionFunction::ListRemove => {
            let index = index_of(function, arguments.pop(), span)?;
            let Some(length) = target.list_len() else {
                return Err(type_error(function, span));
            };
            if index >= length {
                return Err(RuntimeError::new(
                    "R_LIST_INDEX",
                    format!("list_remove index {index} is out of range for length {length}"),
                    span,
                ));
            }
            match target {
                Value::List(items) => {
                    if Shared::strong_count(items) > 1 {
                        charge_allocation(budget, list_bytes(false, length), span)?;
                    }
                    Shared::make_mut(items).remove(index);
                }
                Value::Float64List(items) => {
                    if Shared::strong_count(items) > 1 {
                        charge_allocation(budget, list_bytes(true, length), span)?;
                    }
                    Shared::make_mut(items).remove(index);
                    // An empty list of any type is the same value.
                    if items.is_empty() {
                        *target = Value::List(Shared::new(Vec::new()));
                    }
                }
                _ => return Err(type_error(function, span)),
            }
            Ok(None)
        }
        CollectionFunction::MapRemove => {
            let (Some(Value::Text(key)), Value::Map(map)) = (arguments.pop(), target) else {
                return Err(type_error(function, span));
            };
            if map.contains_key(&key) {
                if Shared::strong_count(map) > 1 {
                    charge_allocation(budget, map_copy_bytes(map), span)?;
                }
                Shared::make_mut(map).remove(&key);
            }
            Ok(None)
        }
        CollectionFunction::TakeItem => take_item(target, arguments.pop(), budget, span).map(Some),
        CollectionFunction::SetAdd | CollectionFunction::SetRemove => {
            let item = arguments.pop().ok_or_else(|| type_error(function, span))?;
            let key = set_key(function, item, limits, span)?;
            // Nothing is copied when the set does not change.
            let held = set_map(function, target, span)?.contains_key(&key);
            if held == (function == CollectionFunction::SetRemove) {
                let items = set_map_mut(function, target, budget, span)?;
                if held {
                    items.remove(&key);
                } else {
                    set_insert(items, key, limits, budget, span)?;
                }
            }
            Ok(None)
        }
        CollectionFunction::SetUnion | CollectionFunction::SetDifference => {
            let other = arguments.pop().ok_or_else(|| type_error(function, span))?;
            let other = set_map(function, &other, span)?;
            let items = set_map_mut(function, target, budget, span)?;
            for (key, _) in other.iter_unordered() {
                if function == CollectionFunction::SetUnion {
                    set_insert(items, key.clone(), limits, budget, span)?;
                } else {
                    items.remove(key);
                }
            }
            Ok(None)
        }
        CollectionFunction::SetIntersection => {
            let other = arguments.pop().ok_or_else(|| type_error(function, span))?;
            let other = set_map(function, &other, span)?;
            let dropped: Vec<SharedText> = set_map(function, target, span)?
                .iter_unordered()
                .filter(|(key, _)| !other.contains_key(key))
                .map(|(key, _)| key.clone())
                .collect();
            if !dropped.is_empty() {
                charge_allocation(budget, list_bytes(false, dropped.len()), span)?;
                let items = set_map_mut(function, target, budget, span)?;
                for key in &dropped {
                    items.remove(key);
                }
            }
            Ok(None)
        }
        CollectionFunction::MapValues
        | CollectionFunction::IntMapKeys
        | CollectionFunction::IntMapValues
        | CollectionFunction::SetFromList => Err(type_error(function, span)),
    }
}

/// Moves the item at `at` out of the list or map in `target`, leaving `Unit` until the
/// instructions that follow put an item back.
fn take_item(
    target: &mut Value,
    at: Option<Value>,
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    let function = CollectionFunction::TakeItem;
    match (target, at) {
        (Value::List(items), at @ Some(Value::Int(_))) => {
            let index = index_of(function, at, span)?;
            let length = items.len();
            if index >= length {
                return Err(RuntimeError::new(
                    "R_LIST_INDEX",
                    format!("index {index} is out of range for length {length}"),
                    span,
                ));
            }
            if Shared::strong_count(items) > 1 {
                charge_allocation(budget, list_bytes(false, length), span)?;
            }
            Ok(std::mem::replace(
                &mut Shared::make_mut(items)[index],
                Value::Unit,
            ))
        }
        (Value::Map(map), Some(Value::Text(key))) => {
            if !map.contains_key(&key) {
                return Err(RuntimeError::new(
                    "R_MAP_KEY_MISSING",
                    format!("map has no key `{key}`"),
                    span,
                ));
            }
            if Shared::strong_count(map) > 1 {
                charge_allocation(budget, map_copy_bytes(map), span)?;
            }
            let item = Shared::make_mut(map)
                .get_mut(&key)
                .ok_or_else(|| type_error(function, span))?;
            Ok(std::mem::replace(item, Value::Unit))
        }
        _ => Err(type_error(function, span)),
    }
}

/// The entries of a map with `Int` keys, in ascending order.
pub(crate) fn int_entries(map: &TextMap) -> Vec<(&SharedText, &Value)> {
    let mut entries: Vec<_> = map.iter_unordered().collect();
    entries.cold_sort_unstable_by(|left, right| int_text_order(left.0, right.0));
    entries
}

/// A function that reads a map and makes a list.
pub fn read_collection(
    function: CollectionFunction,
    mut arguments: Vec<Value>,
    limits: &VmLimits,
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    if function == CollectionFunction::SetFromList {
        let Some(list) = arguments.pop() else {
            return Err(type_error(function, span));
        };
        let Value::List(list) = list else {
            return Err(type_error(function, span));
        };
        charge_allocation(budget, TextMap::ACCOUNTED_HEADER_BYTES, span)?;
        let mut items = TextMap::new();
        for item in list.iter() {
            let key = set_key(function, item.clone(), limits, span)?;
            set_insert(&mut items, key, limits, budget, span)?;
        }
        return Ok(Value::Map(Shared::new(items)));
    }
    let Some(Value::Map(map)) = arguments.pop() else {
        return Err(type_error(function, span));
    };
    charge_allocation(budget, list_bytes(false, map.len()), span)?;
    match function {
        CollectionFunction::MapValues => {
            Ok(Value::from_list_items(map.values().cloned().collect()))
        }
        CollectionFunction::IntMapValues => Ok(Value::from_list_items(
            int_entries(&map)
                .into_iter()
                .map(|(_, value)| value.clone())
                .collect(),
        )),
        CollectionFunction::IntMapKeys => {
            let keys = int_entries(&map)
                .into_iter()
                .map(|(key, _)| {
                    BigInt::parse(key)
                        .map(Value::Int)
                        .map_err(|_| type_error(function, span))
                })
                .collect::<Result<Vec<_>, _>>()?;
            Ok(Value::List(Shared::new(keys)))
        }
        CollectionFunction::ListInsert
        | CollectionFunction::ListRemove
        | CollectionFunction::MapRemove
        | CollectionFunction::TakeItem
        | CollectionFunction::SetFromList
        | CollectionFunction::SetAdd
        | CollectionFunction::SetRemove
        | CollectionFunction::SetUnion
        | CollectionFunction::SetIntersection
        | CollectionFunction::SetDifference => Err(type_error(function, span)),
    }
}

/// The key an item of a set is stored under: its text, or the decimal text of an `Int`.
fn set_key(
    function: CollectionFunction,
    item: Value,
    limits: &VmLimits,
    span: Span,
) -> Result<SharedText, RuntimeError> {
    let key: SharedText = match item {
        Value::Text(text) => text,
        Value::Int(number) => number.to_string().into(),
        _ => return Err(type_error(function, span)),
    };
    if key.len() > limits.max_text_bytes {
        return Err(RuntimeError::new(
            "R_TEXT_LIMIT",
            "a set item exceeds the configured text limit",
            span,
        ));
    }
    Ok(key)
}

/// The items of a set: the map its record holds.
fn set_map(
    function: CollectionFunction,
    set: &Value,
    span: Span,
) -> Result<&Shared<TextMap>, RuntimeError> {
    match set {
        Value::Record(_, fields) => match fields.first() {
            Some(Value::Map(items)) => Ok(items),
            _ => Err(type_error(function, span)),
        },
        _ => Err(type_error(function, span)),
    }
}

/// The items of the set in `target`, to be changed: what anyone else holds is copied first.
fn set_map_mut<'a>(
    function: CollectionFunction,
    target: &'a mut Value,
    budget: &Budget,
    span: Span,
) -> Result<&'a mut TextMap, RuntimeError> {
    let Value::Record(_, fields) = target else {
        return Err(type_error(function, span));
    };
    if Shared::strong_count(fields) > 1 {
        charge_allocation(budget, list_bytes(false, fields.len()), span)?;
    }
    let Some(Value::Map(items)) = Shared::make_mut(fields).first_mut() else {
        return Err(type_error(function, span));
    };
    if Shared::strong_count(items) > 1 {
        charge_allocation(budget, map_copy_bytes(items), span)?;
    }
    Ok(Shared::make_mut(items))
}

/// Adds `key` to the items of a set, charging the entry it takes.
fn set_insert(
    items: &mut TextMap,
    key: SharedText,
    limits: &VmLimits,
    budget: &Budget,
    span: Span,
) -> Result<(), RuntimeError> {
    if items.contains_key(&key) {
        return Ok(());
    }
    if items.len() >= limits.max_collection_items {
        return Err(RuntimeError::new(
            "R_COLLECTION_LIMIT",
            "set exceeds the configured item limit",
            span,
        ));
    }
    charge_allocation(
        budget,
        size_of::<(SharedText, Value)>().saturating_add(key.len()),
        span,
    )?;
    items.insert(key, Value::Bool(true));
    Ok(())
}
