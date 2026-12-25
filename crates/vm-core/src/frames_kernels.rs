//! Column kernels of the frames package (artifact format 118): one pass where a chain of array
//! operations would allocate an array for each step.

use guion_model::{ArrayData, ArrayValue, RuntimeError, Shared, Span, Value};

use crate::{charge_allocation, Budget};

fn invalid(what: &str, span: Span) -> RuntimeError {
    RuntimeError::new("R_TYPE_INVALID", format!("expected {what}"), span)
}

pub(crate) fn floats(value: &Value, span: Span) -> Result<&[f64], RuntimeError> {
    match value {
        Value::Array(array) => match &array.data {
            ArrayData::F64(items) => Ok(items),
            _ => Err(invalid("Array[f64]", span)),
        },
        _ => Err(invalid("Array[f64]", span)),
    }
}

fn array_of(data: ArrayData, size: usize, span: Span) -> Result<Value, RuntimeError> {
    ArrayValue::new(vec![size], data)
        .map(|array| Value::Array(Shared::new(array)))
        .map_err(|(code, message)| RuntimeError::new(code, message, span))
}

pub(crate) fn f64_array(
    items: Vec<f64>,
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    charge_allocation(budget, items.len().saturating_mul(8), span)?;
    let size = items.len();
    array_of(ArrayData::F64(items), size, span)
}

/// The sums of the second, third and fourth powers of the deviations from `mean`, each added in
/// the order `array_sum` adds (pairwise, in blocks of eight running sums), so each has the same
/// bits as `array_sum` of the array of terms.
fn power_sums(items: &[f64], mean: f64) -> [f64; 3] {
    let terms = |x: f64| {
        let d = x - mean;
        let square = d * d;
        [square, square * d, square * square]
    };
    if items.len() > 128 {
        let middle = items.len() / 2;
        let left = power_sums(&items[..middle], mean);
        let right = power_sums(&items[middle..], mean);
        return [left[0] + right[0], left[1] + right[1], left[2] + right[2]];
    }
    if items.len() < 8 {
        return items.iter().fold([0.0; 3], |total, x| {
            let t = terms(*x);
            [total[0] + t[0], total[1] + t[1], total[2] + t[2]]
        });
    }
    let mut lanes = [[0.0f64; 8]; 3];
    let mut chunks = items.chunks_exact(8);
    for chunk in &mut chunks {
        for (lane, x) in chunk.iter().enumerate() {
            let t = terms(*x);
            lanes[0][lane] += t[0];
            lanes[1][lane] += t[1];
            lanes[2][lane] += t[2];
        }
    }
    let mut total =
        lanes.map(|l| ((l[0] + l[1]) + (l[2] + l[3])) + ((l[4] + l[5]) + (l[6] + l[7])));
    for x in chunks.remainder() {
        let t = terms(*x);
        total = [total[0] + t[0], total[1] + t[1], total[2] + t[2]];
    }
    total
}

/// The smallest and largest value, a tie keeping the earlier one (which shows in the sign of a zero). Sixteen running
/// values a side let the comparisons vectorize; `first` is the first item.
fn extremes(items: &[f64], first: f64) -> (f64, f64) {
    let mut low = [first; 16];
    let mut high = [first; 16];
    let mut chunks = items.chunks_exact(16);
    for chunk in &mut chunks {
        for ((low, high), &x) in low.iter_mut().zip(&mut high).zip(chunk) {
            *low = if x < *low { x } else { *low };
            *high = if x > *high { x } else { *high };
        }
    }
    let smaller = |a: f64, b: f64| if b < a { b } else { a };
    let larger = |a: f64, b: f64| if b > a { b } else { a };
    let rest = chunks.remainder().iter();
    let low = rest
        .clone()
        .fold(low.into_iter().fold(first, smaller), |a, &b| smaller(a, b));
    let high = rest.fold(high.into_iter().fold(first, larger), |a, &b| larger(a, b));
    // Which of -0.0 and 0.0 the lanes kept says nothing about which came first.
    let earliest = |found: f64| {
        if found == 0.0 {
            *items.iter().find(|x| **x == 0.0).expect("a zero was found")
        } else {
            found
        }
    };
    (earliest(low), earliest(high))
}

/// `Moments`: mean, the sums of the second to fourth powers of the deviations, minimum, maximum.
pub(crate) fn moments(
    operands: &[Value],
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    let items = floats(&operands[0], span)?;
    let mut out = vec![0.0; 6];
    if let Some(first) = items.first() {
        let mean = crate::array_compute::pairwise_sum(items) / items.len() as f64;
        out[0] = mean;
        out[1..4].copy_from_slice(&power_sums(items, mean));
        let (low, high) = extremes(items, *first);
        out[4] = low;
        out[5] = high;
        if let Some(index) = out.iter().position(|value| !value.is_finite()) {
            return Err(RuntimeError::new(
                "R_FLOAT_NONFINITE",
                format!("native_moments is not finite at element {index}"),
                span,
            ));
        }
    }
    f64_array(out, budget, span)
}

/// `RoundEven`: numpy's `round` to a number of decimals, halves to the even neighbour.
pub(crate) fn round_even(
    operands: &[Value],
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    let items = floats(&operands[0], span)?;
    let (Value::Float64(scale), Value::Bool(up)) = (&operands[1], &operands[2]) else {
        return Err(invalid("a Float64 and a Bool", span));
    };
    let (scale, up) = (scale.get(), *up);
    let round = |x: f64| {
        let rounded = if up {
            (x * scale).round_ties_even() / scale
        } else {
            (x / scale).round_ties_even() * scale
        };
        if x < 0.0 && rounded == 0.0 {
            -0.0
        } else {
            rounded
        }
    };
    let out: Vec<f64> = items.iter().map(|&x| round(x)).collect();
    if let Some(index) = out.iter().position(|value| !value.is_finite()) {
        return Err(RuntimeError::new(
            "R_FLOAT_NONFINITE",
            format!("native_round_even is not finite at element {index}"),
            span,
        ));
    }
    f64_array(out, budget, span)
}

/// `RunningExtreme`: the running largest or smallest of the valid values.
pub(crate) fn running_extreme(
    operands: &[Value],
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    let items = floats(&operands[0], span)?;
    let valid = match &operands[1] {
        Value::Array(array) => match &array.data {
            ArrayData::Bool(flags) => flags,
            _ => return Err(invalid("Array[bool]", span)),
        },
        _ => return Err(invalid("Array[bool]", span)),
    };
    let Value::Bool(largest) = operands[2] else {
        return Err(invalid("Bool", span));
    };
    if valid.len() != items.len() {
        return Err(RuntimeError::new(
            "R_ARRAY_SHAPE",
            "native_running_extreme needs values and flags of one length",
            span,
        ));
    }
    let mut best = if largest {
        f64::NEG_INFINITY
    } else {
        f64::INFINITY
    };
    let out: Vec<f64> = items
        .iter()
        .zip(valid)
        .map(|(&x, &there)| {
            if !there {
                return 0.0;
            }
            if (largest && x >= best) || (!largest && x <= best) {
                best = x;
            }
            best
        })
        .collect();
    f64_array(out, budget, span)
}

#[cfg(test)]
mod extreme_tests {
    use super::extremes;

    /// The lanes give what one pass from the front gives, signed zeros included.
    #[test]
    fn extremes_match_one_pass() {
        let mut state = 7u64;
        for length in [1, 2, 15, 16, 17, 40, 333] {
            for _ in 0..400 {
                let items: Vec<f64> = (0..length)
                    .map(|_| {
                        state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
                        [-1.5, -0.0, 0.0, 1.5, 3.0][(state >> 33) as usize % 5]
                    })
                    .collect();
                let first = items[0];
                let expected = items.iter().fold((first, first), |(low, high), &x| {
                    (
                        if x < low { x } else { low },
                        if x > high { x } else { high },
                    )
                });
                let found = extremes(&items, first);
                assert_eq!(
                    (found.0.to_bits(), found.1.to_bits()),
                    (expected.0.to_bits(), expected.1.to_bits()),
                    "{items:?}"
                );
            }
        }
    }
}
