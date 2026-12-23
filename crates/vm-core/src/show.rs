//! Showing values (artifact format 117): `to_text`, f-text formats, the text padding functions
//! and the message of a failed `assert`. One implementation serves the interpreter, the browser
//! VM and the machine-code value bridge.

use guion_model::{
    inspect_value, FormatOperand, FormatSpec, Op, RecordDefinition, RuntimeError, ShowFunction,
    Span, Value, FORMAT_DECIMALS_LIMIT,
};

use crate::{charge_allocation, Budget, LimitedString, VmLimits};

/// How many operands `apply_show` takes for `op`, and `None` for any other instruction.
pub fn show_arity(op: &Op) -> Option<usize> {
    match op {
        Op::Show(function) => Some(function.arity()),
        Op::Format(_) => Some(1),
        _ => None,
    }
}

fn text_limit(limits: &VmLimits, span: Span) -> RuntimeError {
    RuntimeError::new(
        "R_TEXT_LIMIT",
        format!("text exceeds the limit of {} bytes", limits.max_text_bytes),
        span,
    )
}

fn invalid(span: Span) -> RuntimeError {
    RuntimeError::new(
        "R_TYPE_INVALID",
        "show instruction has an operand of the wrong type",
        span,
    )
}

/// The text `print` shows for `value`.
fn shown(value: &Value, limits: &VmLimits, span: Span) -> Result<String, RuntimeError> {
    use std::fmt::Write as _;
    let mut text = LimitedString::new(limits.max_text_bytes);
    write!(&mut text, "{value}").map_err(|_| text_limit(limits, span))?;
    Ok(text.value)
}

/// Runs `Op::Show` or `Op::Format` on its operands, which are in the order they were pushed.
pub fn apply_show(
    op: &Op,
    operands: &[Value],
    limits: &VmLimits,
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    let result = match (op, operands) {
        (Op::Show(ShowFunction::ToText), [value]) => match value {
            Value::Text(text) => return Ok(Value::Text(text.clone())),
            value => shown(value, limits, span)?,
        },
        (Op::Show(ShowFunction::FormatFloat), [Value::Float64(value), Value::Int(decimals)]) => {
            let decimals = decimals
                .to_i64()
                .and_then(|decimals| usize::try_from(decimals).ok())
                .filter(|decimals| *decimals <= FORMAT_DECIMALS_LIMIT)
                .ok_or_else(|| {
                    RuntimeError::new(
                        "R_FORMAT_ARGUMENT",
                        format!("format_float takes 0 to {FORMAT_DECIMALS_LIMIT} decimals"),
                        span,
                    )
                })?;
            format!("{:.decimals$}", value.get())
        }
        (Op::Show(ShowFunction::TextRepeat), [Value::Text(text), Value::Int(count)]) => {
            if text.is_empty() || count.to_i64().is_some_and(|count| count <= 0) {
                String::new()
            } else {
                // A count that does not fit, negative or not, is told apart by its sign.
                if count.to_i64().is_none() && count.to_string().starts_with('-') {
                    return Ok(Value::Text(String::new().into()));
                }
                let count = count
                    .to_i64()
                    .and_then(|count| usize::try_from(count).ok())
                    .filter(|count| {
                        text.len()
                            .checked_mul(*count)
                            .is_some_and(|bytes| bytes <= limits.max_text_bytes)
                    })
                    .ok_or_else(|| text_limit(limits, span))?;
                text.repeat(count)
            }
        }
        (
            Op::Show(function @ (ShowFunction::TextPadLeft | ShowFunction::TextPadRight)),
            [Value::Text(text), Value::Int(width)],
        ) => {
            let width = match width.to_i64() {
                Some(width) => {
                    usize::try_from(width.max(0)).map_err(|_| text_limit(limits, span))?
                }
                None if width.to_string().starts_with('-') => 0,
                None => return Err(text_limit(limits, span)),
            };
            let pad = width.saturating_sub(text.chars().count());
            if pad == 0 {
                return Ok(Value::Text(text.clone()));
            }
            if text
                .len()
                .checked_add(pad)
                .is_none_or(|bytes| bytes > limits.max_text_bytes)
            {
                return Err(text_limit(limits, span));
            }
            let spaces = " ".repeat(pad);
            if *function == ShowFunction::TextPadLeft {
                spaces + text
            } else {
                text.to_string() + &spaces
            }
        }
        (Op::Format(spec), [value]) => {
            let spec = FormatSpec::parse(spec).map_err(|_| invalid(span))?;
            let operand = match value {
                Value::Int(_) => FormatOperand::Int,
                Value::Float64(_) => FormatOperand::Float64,
                Value::Text(_) => FormatOperand::Text,
                _ => FormatOperand::Other,
            };
            spec.check(operand).map_err(|_| invalid(span))?;
            if spec.width() > limits.max_text_bytes {
                return Err(text_limit(limits, span));
            }
            // Any other value is formatted as its text, which is bounded first.
            let text = match operand {
                FormatOperand::Other => {
                    spec.apply(&Value::Text(shown(value, limits, span)?.into()))
                }
                _ => spec.apply(value),
            };
            if text.len() > limits.max_text_bytes {
                return Err(text_limit(limits, span));
            }
            text
        }
        _ => return Err(invalid(span)),
    };
    if result.len() > limits.max_text_bytes {
        return Err(text_limit(limits, span));
    }
    charge_allocation(budget, result.len(), span)?;
    Ok(Value::Text(result.into()))
}

/// The error of a failed `assert` (`Op::AssertValues` and `Op::AssertFail`).
pub fn assertion_error(
    operands: Option<(&Value, &Value)>,
    message: Option<&Value>,
    records: &[RecordDefinition],
    span: Span,
) -> RuntimeError {
    let mut text = String::from("assertion failed");
    if let Some(Value::Text(message)) = message {
        text.push_str(": ");
        text.push_str(message);
    }
    if let Some((left, right)) = operands {
        text.push_str("\n  left: ");
        text.push_str(&inspect_value(left, records));
        text.push_str("\n  right: ");
        text.push_str(&inspect_value(right, records));
    }
    RuntimeError::new("R_ASSERTION", text, span)
}
