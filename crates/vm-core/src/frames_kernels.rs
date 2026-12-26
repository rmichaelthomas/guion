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

/// The ranges a pairwise sum of `len` items splits into `depth` halvings down (fewer where a
/// half is down to a single block).
fn halves(start: usize, len: usize, depth: u32, out: &mut Vec<std::ops::Range<usize>>) {
    if depth == 0 || len <= 128 {
        out.push(start..start + len);
        return;
    }
    let middle = len / 2;
    halves(start, middle, depth - 1, out);
    halves(start + middle, len - middle, depth - 1, out);
}

/// Adds the results for the ranges `halves` gave, in the order of the halvings.
fn join_halves<R>(
    parts: &mut impl Iterator<Item = R>,
    len: usize,
    depth: u32,
    add: &impl Fn(R, R) -> R,
) -> Option<R> {
    if depth == 0 || len <= 128 {
        return parts.next();
    }
    let middle = len / 2;
    let left = join_halves(parts, middle, depth - 1, add)?;
    let right = join_halves(parts, len - middle, depth - 1, add)?;
    Some(add(left, right))
}

/// `sum(items)` for a pairwise `sum`, on several threads: each takes whole subtrees of the
/// pairwise halving, and their results are added as the halving would, so the bits are those of
/// one thread.
fn tree_sum<R: Send + Sync>(
    items: &[f64],
    threads: usize,
    sum: impl Fn(&[f64]) -> R + Sync,
    add: impl Fn(R, R) -> R,
) -> R {
    if threads <= 1 {
        return sum(items);
    }
    let depth = (threads * 4).next_power_of_two().trailing_zeros();
    let mut ranges = Vec::new();
    halves(0, items.len(), depth, &mut ranges);
    let slots: Vec<std::sync::OnceLock<R>> = ranges.iter().map(|_| Default::default()).collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    crate::parallel::run_on_pool(threads, &|| loop {
        let at = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let Some(range) = ranges.get(at) else { return };
        let _ = slots[at].set(sum(&items[range.clone()]));
    });
    let mut parts = slots
        .into_iter()
        .filter_map(std::sync::OnceLock::into_inner);
    match join_halves(&mut parts, items.len(), depth, &add) {
        Some(total) => total,
        None => sum(items),
    }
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
        let threads = crate::parallel::threads_for_elements(items.len());
        let add = |a: f64, b: f64| a + b;
        let total = tree_sum(items, threads, crate::array_compute::pairwise_sum, add);
        let mean = total / items.len() as f64;
        out[0] = mean;
        out[1..4].copy_from_slice(&tree_sum(
            items,
            threads,
            |part| power_sums(part, mean),
            |a, b| [a[0] + b[0], a[1] + b[1], a[2] + b[2]],
        ));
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

#[cfg(test)]
mod tree_sum_tests {
    use super::{power_sums, tree_sum};

    /// The sums have the bits one thread gives, whatever the number of threads and the length.
    #[test]
    fn threads_do_not_change_the_sums() {
        for len in [1usize, 130, 1_001, 65_537, 300_001] {
            let items: Vec<f64> = (0..len).map(|row| (row as f64 + 0.5).sin() * 1e3).collect();
            for threads in [2, 3, 8, 13] {
                let sum = |threads| {
                    tree_sum(
                        &items,
                        threads,
                        crate::array_compute::pairwise_sum,
                        |a, b| a + b,
                    )
                };
                assert_eq!(sum(1).to_bits(), sum(threads).to_bits(), "{len} {threads}");
                let powers = |threads| {
                    tree_sum(
                        &items,
                        threads,
                        |part| power_sums(part, 0.25),
                        |a, b| [a[0] + b[0], a[1] + b[1], a[2] + b[2]],
                    )
                    .map(f64::to_bits)
                };
                assert_eq!(powers(1), powers(threads), "{len} {threads}");
            }
        }
    }
}
