//! The list toolkit behind `Op::List` (artifact format 92): `list_slice`, `list_concat` and `+` on
//! lists, `list_reverse`, `list_contains`, `list_index_of`, `list_count`, `list_range`,
//! `list_range_step`, `list_sum`, `list_min`, `list_max`, `list_argsort` and `list_take`.
//!
//! One implementation serves the native host's interpreter, the browser VM's host and the
//! machine-code tier's value bridge, so they cannot drift. Every result is a new immutable list
//! charged to the allocation budget the way `list_push` charges a copy.

use crate::{charge_allocation, ordering, value_limit_error, Budget, HostOpContext, VmLimits};
use guion_model::{BigInt, Float64, ListFunction, Op, RuntimeError, Shared, Span, Value};
use std::mem::size_of;

/// Runs `Op::List` on the frame in `context`. `Ok(false)` means the instruction is not one and
/// nothing was touched.
pub fn run_list_instruction(
    context: &mut HostOpContext<'_>,
    limits: &VmLimits,
) -> Result<bool, RuntimeError> {
    let Op::List(function) = context.instruction.op else {
        return Ok(false);
    };
    let span = context.instruction.span;
    let arity = function.arity();
    if context.stack.len() < arity {
        return Err(RuntimeError::new(
            "R_STACK_INVALID",
            "verified bytecode stack underflow",
            span,
        ));
    }
    let arguments = context.stack.split_off(context.stack.len() - arity);
    let value = apply_list_function(function, arguments, limits, context.budget.as_ref(), span)?;
    context.stack.push(value);
    Ok(true)
}

fn type_error(function: ListFunction, span: Span) -> RuntimeError {
    RuntimeError::new(
        "R_TYPE_INVALID",
        format!(
            "{} received an operand of the wrong type",
            function.builtin_name()
        ),
        span,
    )
}

fn list_length(list: &Value) -> Option<usize> {
    list.list_len()
}

/// The bytes a new list of `length` items takes, in the representation `from_list_items` picks.
fn list_bytes(floats: bool, length: usize) -> usize {
    if floats {
        size_of::<Vec<Float64>>().saturating_add(length.saturating_mul(size_of::<Float64>()))
    } else {
        size_of::<Vec<Value>>().saturating_add(length.saturating_mul(size_of::<Value>()))
    }
}

fn limit_error(function: ListFunction, span: Span) -> RuntimeError {
    RuntimeError::new(
        "R_COLLECTION_LIMIT",
        format!(
            "{} result exceeds the configured item limit",
            function.builtin_name()
        ),
        span,
    )
}

fn empty_list() -> Value {
    Value::List(Shared::new(Vec::new()))
}

/// Applies `function` to `arguments`, given in the order they were pushed.
pub fn apply_list_function(
    function: ListFunction,
    mut arguments: Vec<Value>,
    limits: &VmLimits,
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    if arguments.len() != function.arity() {
        return Err(type_error(function, span));
    }
    let name = function.builtin_name();
    match function {
        ListFunction::Slice => {
            let end = arguments.pop().expect("arity checked");
            let start = arguments.pop().expect("arity checked");
            let list = arguments.pop().expect("arity checked");
            let (Value::Int(start), Value::Int(end)) = (start, end) else {
                return Err(type_error(function, span));
            };
            let (Some(start), Some(end)) = (start.to_usize(), end.to_usize()) else {
                return Err(RuntimeError::new(
                    "R_INDEX_INVALID",
                    "list slice bounds must be non-negative machine-sized integers",
                    span,
                ));
            };
            let Some(length) = list_length(&list) else {
                return Err(type_error(function, span));
            };
            if start > end {
                return Err(RuntimeError::new(
                    "R_INDEX_BOUNDS",
                    format!("list slice start {start} exceeds end {end}"),
                    span,
                ));
            }
            if end > length {
                return Err(RuntimeError::new(
                    "R_INDEX_BOUNDS",
                    format!("list slice range {start}..{end} is out of bounds for length {length}"),
                    span,
                ));
            }
            match &list {
                Value::Float64List(items) if end > start => {
                    charge_allocation(budget, list_bytes(true, end - start), span)?;
                    Ok(Value::Float64List(Shared::new(items[start..end].to_vec())))
                }
                Value::List(items) => {
                    charge_allocation(budget, list_bytes(false, end - start), span)?;
                    Ok(Value::List(Shared::new(items[start..end].to_vec())))
                }
                _ => {
                    charge_allocation(budget, list_bytes(false, 0), span)?;
                    Ok(empty_list())
                }
            }
        }
        ListFunction::Concat => {
            let right = arguments.pop().expect("arity checked");
            let left = arguments.pop().expect("arity checked");
            let (Some(left_length), Some(right_length)) = (list_length(&left), list_length(&right))
            else {
                return Err(type_error(function, span));
            };
            let total = left_length.saturating_add(right_length);
            if total > limits.max_collection_items {
                return Err(limit_error(function, span));
            }
            match (&left, &right) {
                (Value::Float64List(a), Value::Float64List(b)) => {
                    charge_allocation(budget, list_bytes(true, total), span)?;
                    let mut items = Vec::with_capacity(total);
                    items.extend_from_slice(a);
                    items.extend_from_slice(b);
                    Ok(Value::Float64List(Shared::new(items)))
                }
                (Value::Float64List(a), Value::List(_)) if right_length == 0 => {
                    charge_allocation(budget, list_bytes(true, total), span)?;
                    Ok(Value::Float64List(Shared::new(a.as_ref().clone())))
                }
                (Value::List(_), Value::Float64List(b)) if left_length == 0 => {
                    charge_allocation(budget, list_bytes(true, total), span)?;
                    Ok(Value::Float64List(Shared::new(b.as_ref().clone())))
                }
                (Value::List(a), Value::List(b)) => {
                    charge_allocation(budget, list_bytes(false, total), span)?;
                    let mut items = Vec::with_capacity(total);
                    items.extend_from_slice(a);
                    items.extend_from_slice(b);
                    Ok(Value::List(Shared::new(items)))
                }
                _ => Err(type_error(function, span)),
            }
        }
        ListFunction::Reverse => {
            let list = arguments.pop().expect("arity checked");
            match &list {
                Value::Float64List(items) => {
                    charge_allocation(budget, list_bytes(true, items.len()), span)?;
                    let mut items = items.as_ref().clone();
                    items.reverse();
                    Ok(Value::Float64List(Shared::new(items)))
                }
                Value::List(items) => {
                    charge_allocation(budget, list_bytes(false, items.len()), span)?;
                    let mut items = items.as_ref().clone();
                    items.reverse();
                    Ok(Value::List(Shared::new(items)))
                }
                _ => Err(type_error(function, span)),
            }
        }
        ListFunction::Contains | ListFunction::IndexOf | ListFunction::Count => {
            let needle = arguments.pop().expect("arity checked");
            let list = arguments.pop().expect("arity checked");
            let matches = |index: usize| -> bool {
                match &list {
                    Value::Float64List(items) => {
                        matches!(&needle, Value::Float64(value) if *value == items[index])
                    }
                    Value::List(items) => items[index] == needle,
                    _ => false,
                }
            };
            let Some(length) = list_length(&list) else {
                return Err(type_error(function, span));
            };
            match function {
                ListFunction::Contains => Ok(Value::Bool((0..length).any(matches))),
                ListFunction::IndexOf => Ok(match (0..length).find(|index| matches(*index)) {
                    Some(index) => {
                        Value::OptionSome(Box::new(Value::Int(BigInt::from_usize(index))))
                    }
                    None => Value::OptionNone,
                }),
                _ => Ok(Value::Int(BigInt::from_usize(
                    (0..length).filter(|index| matches(*index)).count(),
                ))),
            }
        }
        ListFunction::Range | ListFunction::RangeStep => {
            let step = if function == ListFunction::RangeStep {
                Some(arguments.pop().expect("arity checked"))
            } else {
                None
            };
            let end = arguments.pop().expect("arity checked");
            let start = arguments.pop().expect("arity checked");
            let (Value::Int(start), Value::Int(end)) = (start, end) else {
                return Err(type_error(function, span));
            };
            let step = match step {
                None => BigInt::one(),
                Some(Value::Int(step)) => step,
                Some(_) => return Err(type_error(function, span)),
            };
            if step.is_zero() {
                return Err(RuntimeError::new(
                    "R_RANGE_STEP",
                    "list_range_step requires a non-zero step",
                    span,
                ));
            }
            // The same walk `for i in range(...)` takes: up while below `end` for a positive
            // step, down while above `end` for a negative one; an empty range is an empty list.
            let ascending = !step.is_negative();
            let (distance, stride) = if ascending {
                (&end - &start, step.clone())
            } else {
                (&start - &end, &BigInt::zero() - &step)
            };
            let count = if distance.is_negative() || distance.is_zero() {
                0
            } else {
                let rounded = &(&distance + &stride) - &BigInt::one();
                let (quotient, _) = rounded
                    .trunc_div_rem(&stride)
                    .expect("the stride is non-zero");
                match quotient.to_usize() {
                    Some(count) if count <= limits.max_collection_items => count,
                    _ => return Err(limit_error(function, span)),
                }
            };
            charge_allocation(budget, list_bytes(false, count), span)?;
            let mut items = Vec::with_capacity(count);
            let mut current = start;
            let signed_step = step;
            for _ in 0..count {
                let next = &current + &signed_step;
                items.push(Value::Int(std::mem::replace(&mut current, next)));
            }
            if let Some(error) = items
                .last()
                .and_then(|last| value_limit_error(last, limits, span))
            {
                return Err(error);
            }
            Ok(Value::List(Shared::new(items)))
        }
        ListFunction::Sum | ListFunction::SumFloat => {
            let list = arguments.pop().expect("arity checked");
            match (&list, function) {
                (Value::Float64List(items), ListFunction::SumFloat) => {
                    let mut total = 0.0_f64;
                    for item in items.iter() {
                        total += item.get();
                        if !total.is_finite() {
                            return Err(nonfinite(span));
                        }
                    }
                    Float64::new(total)
                        .map(Value::Float64)
                        .ok_or_else(|| nonfinite(span))
                }
                (Value::List(items), ListFunction::SumFloat) if items.is_empty() => {
                    Ok(Value::Float64(Float64::new(0.0).expect("zero is finite")))
                }
                (Value::List(items), ListFunction::Sum) => {
                    let mut total = BigInt::zero();
                    for item in items.iter() {
                        let Value::Int(item) = item else {
                            return Err(type_error(function, span));
                        };
                        total = &total + item;
                    }
                    let result = Value::Int(total);
                    match value_limit_error(&result, limits, span) {
                        Some(error) => Err(error),
                        None => Ok(result),
                    }
                }
                _ => Err(type_error(function, span)),
            }
        }
        ListFunction::Min | ListFunction::Max => {
            let list = arguments.pop().expect("arity checked");
            let lower = function == ListFunction::Min;
            // The first occurrence wins a tie, and `Float64` compares as `<` and `>` do, so
            // `-0.0` and `0.0` tie; this is `array_min`'s rule, not `sort`'s total order.
            match &list {
                Value::Float64List(items) if items.is_empty() => Ok(Value::OptionNone),
                Value::Float64List(items) => {
                    let mut best = items[0];
                    for item in items.iter().skip(1) {
                        if (lower && item.get() < best.get()) || (!lower && item.get() > best.get())
                        {
                            best = *item;
                        }
                    }
                    Ok(Value::OptionSome(Box::new(Value::Float64(best))))
                }
                Value::List(items) => {
                    let mut iterator = items.iter();
                    let Some(first) = iterator.next() else {
                        return Ok(Value::OptionNone);
                    };
                    let Value::Int(mut best) = first.clone() else {
                        return Err(type_error(function, span));
                    };
                    for item in iterator {
                        let Value::Int(item) = item else {
                            return Err(type_error(function, span));
                        };
                        if (lower && *item < best) || (!lower && *item > best) {
                            best = item.clone();
                        }
                    }
                    Ok(Value::OptionSome(Box::new(Value::Int(best))))
                }
                _ => Err(type_error(function, span)),
            }
        }
        ListFunction::Argsort => {
            let list = arguments.pop().expect("arity checked");
            let Some(length) = list_length(&list) else {
                return Err(type_error(function, span));
            };
            if length > limits.max_collection_items {
                return Err(limit_error(function, span));
            }
            // The order, its merge scratch and the visited marks, and the result list.
            charge_allocation(
                budget,
                size_of::<Vec<usize>>()
                    .saturating_mul(2)
                    .saturating_add(length.saturating_mul(size_of::<usize>().saturating_mul(2)))
                    .saturating_add(list_bytes(false, length)),
                span,
            )?;
            let order = match &list {
                Value::Float64List(items) => ordering::stable_sort_order(
                    length,
                    |left, right| {
                        guion_model::sort_order_f64(items[left].get(), items[right].get())
                    },
                    budget,
                    span,
                )?,
                Value::List(items) => {
                    if let Some(first) = items.first() {
                        let kind = std::mem::discriminant(first);
                        if !items.iter().all(|item| {
                            matches!(item, Value::Int(_) | Value::Float64(_) | Value::Text(_))
                                && std::mem::discriminant(item) == kind
                        }) {
                            return Err(RuntimeError::new(
                                "R_TYPE_INVALID",
                                "sort requires a List of Text, Int or Float64",
                                span,
                            ));
                        }
                    }
                    ordering::stable_sort_order(
                        length,
                        |left, right| match (&items[left], &items[right]) {
                            (Value::Int(a), Value::Int(b)) => a.cmp(b),
                            (Value::Float64(a), Value::Float64(b)) => {
                                guion_model::sort_order_f64(a.get(), b.get())
                            }
                            (Value::Text(a), Value::Text(b)) => a.as_bytes().cmp(b.as_bytes()),
                            _ => std::cmp::Ordering::Equal,
                        },
                        budget,
                        span,
                    )?
                }
                _ => return Err(type_error(function, span)),
            };
            Ok(Value::List(Shared::new(
                order
                    .into_iter()
                    .map(|index| Value::Int(BigInt::from_usize(index)))
                    .collect(),
            )))
        }
        ListFunction::Take => {
            let indices = arguments.pop().expect("arity checked");
            let list = arguments.pop().expect("arity checked");
            // An empty `List[Int]` is `Value::List`, as is every non-empty one.
            let (Value::List(indices), Some(length)) = (&indices, list_length(&list)) else {
                return Err(type_error(function, span));
            };
            let mut positions = Vec::with_capacity(indices.len());
            for index in indices.iter() {
                let Value::Int(index) = index else {
                    return Err(type_error(function, span));
                };
                let position = index.to_usize().ok_or_else(|| {
                    RuntimeError::new(
                        "R_LIST_INDEX",
                        format!("{name} index must be a non-negative machine-sized integer"),
                        span,
                    )
                })?;
                if position >= length {
                    return Err(RuntimeError::new(
                        "R_LIST_INDEX",
                        format!("{name} index {position} is out of range for length {length}"),
                        span,
                    ));
                }
                positions.push(position);
            }
            match &list {
                Value::Float64List(items) if !positions.is_empty() => {
                    charge_allocation(budget, list_bytes(true, positions.len()), span)?;
                    Ok(Value::Float64List(Shared::new(
                        positions.iter().map(|position| items[*position]).collect(),
                    )))
                }
                Value::List(items) => {
                    charge_allocation(budget, list_bytes(false, positions.len()), span)?;
                    Ok(Value::List(Shared::new(
                        positions
                            .iter()
                            .map(|position| items[*position].clone())
                            .collect(),
                    )))
                }
                _ => {
                    charge_allocation(budget, list_bytes(false, 0), span)?;
                    Ok(empty_list())
                }
            }
        }
    }
}

fn nonfinite(span: Span) -> RuntimeError {
    RuntimeError::new(
        "R_FLOAT_NONFINITE",
        "Float64 operation produced a non-finite value",
        span,
    )
}
