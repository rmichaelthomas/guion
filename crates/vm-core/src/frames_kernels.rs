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

/// `power_sums` with the halves of the first `levels` splits on threads of their own: the same
/// tree of additions, so the same bits.
fn power_sums_forked(items: &[f64], mean: f64, levels: u32) -> [f64; 3] {
    if levels == 0 || items.len() <= 128 {
        return power_sums(items, mean);
    }
    let (first, second) = items.split_at(items.len() / 2);
    let (left, right) = std::thread::scope(|scope| {
        let other = std::thread::Builder::new()
            .spawn_scoped(scope, || power_sums_forked(second, mean, levels - 1));
        let left = power_sums_forked(first, mean, levels - 1);
        let right = match other {
            Ok(handle) => handle.join().expect("a sum thread"),
            Err(_) => power_sums_forked(second, mean, 0),
        };
        (left, right)
    });
    [left[0] + right[0], left[1] + right[1], left[2] + right[2]]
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
        // Two levels of splits are four threads; one thread where there is only one.
        let levels = crate::parallel::threads_for_elements(items.len())
            .min(4)
            .ilog2();
        out[1..4].copy_from_slice(&power_sums_forked(items, mean, levels));
        let (low, high) = items.iter().fold((*first, *first), |(low, high), &x| {
            (
                if x < low { x } else { low },
                if x > high { x } else { high },
            )
        });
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
mod forked_sum_tests {
    use super::{power_sums, power_sums_forked};

    #[test]
    fn forked_power_sums_have_the_bits_of_one_thread() {
        let items: Vec<f64> = (0..200_003)
            .map(|i| (f64::from(i) * 0.731).sin() * 1e3 + f64::from(i % 17) * 1e-7)
            .collect();
        for levels in 1..4 {
            let forked = power_sums_forked(&items, 0.125, levels).map(f64::to_bits);
            assert_eq!(forked, power_sums(&items, 0.125).map(f64::to_bits));
        }
    }
}
