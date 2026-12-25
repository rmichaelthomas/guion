//! Arithmetic, comparison, logic, math, reduction, ordering, linear-algebra and generator
//! kernels for `Op::Array`.

use std::borrow::Cow;

use guion_model::{
    shape_size, ArrayData, ArrayFunction, ArrayValue, BigInt, ElementType, MathFunction, Shared,
    Value,
};

use crate::array::{float_value, with_element, ArrayError, Charge, Element, Release};
use crate::matmul;
use crate::parallel::{for_each_chunk_mut, threads_for_elements};

pub(crate) fn error<T>(code: &'static str, message: impl Into<String>) -> Result<T, ArrayError> {
    Err((code, message.into()))
}

pub(crate) fn array_bytes(element: ElementType, rank: usize, size: usize) -> usize {
    std::mem::size_of::<ArrayValue>()
        .saturating_add(rank.saturating_mul(std::mem::size_of::<usize>()))
        .saturating_add(size.saturating_mul(element.width()))
}

pub(crate) fn finish<T: Element>(shape: Vec<usize>, data: Vec<T>) -> Result<Value, ArrayError> {
    Ok(Value::Array(Shared::new(ArrayValue::new(
        shape,
        T::wrap(data),
    )?)))
}

/// Builds a vector of `size` elements by letting `fill(offset, chunk)` write each disjoint
/// chunk of its spare capacity on several threads. The length is set only once every chunk
/// has succeeded, so an error never exposes an unwritten element.
pub(crate) fn collect_chunks<T: Element, E: Send>(
    size: usize,
    threads: usize,
    fill: impl Fn(usize, &mut [std::mem::MaybeUninit<T>]) -> Result<(), E> + Sync,
) -> Result<Vec<T>, E> {
    let mut out: Vec<T> = Vec::with_capacity(size);
    for_each_chunk_mut(&mut out.spare_capacity_mut()[..size], threads, fill)?;
    // SAFETY: `for_each_chunk_mut` returned `Ok`, so `fill` ran to completion over every chunk
    // and the chunks tile `0..size` exactly; each of those elements was written, and the
    // capacity is at least `size`.
    unsafe { out.set_len(size) };
    Ok(out)
}

/// The operands of one element-wise kernel call over equal-length buffers.
#[derive(Clone, Copy)]
enum Operands<'a, T> {
    Pair(&'a [T], &'a [T]),
    ScalarRight(&'a [T], T),
    ScalarLeft(T, &'a [T]),
}

/// Writes `f(x, y)` over `out`, which starts at element `offset` of the whole result.
/// Returns the failing code and global index of the first failure in the chunk, and records
/// in `unacceptable` whether a result of the `_raw` operations was not finite.
fn fill_zipped<T: Numeric>(
    operands: Operands<'_, T>,
    offset: usize,
    out: &mut [std::mem::MaybeUninit<T>],
    f: &impl Fn(T, T) -> Result<T, &'static str>,
    unacceptable: &std::sync::atomic::AtomicBool,
) -> Result<(), (&'static str, usize)> {
    let mut bad = false;
    let end = offset + out.len();
    let result = (|| {
        match operands {
            Operands::Pair(a, b) => {
                for (i, ((slot, x), y)) in out
                    .iter_mut()
                    .zip(&a[offset..end])
                    .zip(&b[offset..end])
                    .enumerate()
                {
                    let value = f(*x, *y).map_err(|code| (code, offset + i))?;
                    bad |= !value.acceptable();
                    slot.write(value);
                }
            }
            Operands::ScalarRight(a, y) => {
                for (i, (slot, x)) in out.iter_mut().zip(&a[offset..end]).enumerate() {
                    let value = f(*x, y).map_err(|code| (code, offset + i))?;
                    bad |= !value.acceptable();
                    slot.write(value);
                }
            }
            Operands::ScalarLeft(x, b) => {
                for (i, (slot, y)) in out.iter_mut().zip(&b[offset..end]).enumerate() {
                    let value = f(x, *y).map_err(|code| (code, offset + i))?;
                    bad |= !value.acceptable();
                    slot.write(value);
                }
            }
        }
        Ok(())
    })();
    if bad {
        unacceptable.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    result
}

pub(crate) fn array_arg(args: &[Value], index: usize) -> Result<&ArrayValue, ArrayError> {
    match &args[index] {
        Value::Array(array) => Ok(array),
        other => error(
            "R_TYPE_INVALID",
            format!("expected an array, found {other}"),
        ),
    }
}

pub(crate) fn int_arg(args: &[Value], index: usize) -> Result<i128, ArrayError> {
    match &args[index] {
        Value::Int(value) => Ok(value
            .to_i64()
            .map(i128::from)
            .unwrap_or(if value.is_negative() {
                i128::MIN
            } else {
                i128::MAX
            })),
        other => error("R_TYPE_INVALID", format!("expected Int, found {other}")),
    }
}

fn float_arg(args: &[Value], index: usize) -> Result<f64, ArrayError> {
    match &args[index] {
        Value::Float64(value) => Ok(value.get()),
        other => error("R_TYPE_INVALID", format!("expected Float64, found {other}")),
    }
}

/// Arithmetic on one numeric element type. Integer results that leave the type's range and
/// float results that are not finite are errors.
pub(crate) trait Numeric: Element {
    fn add(self, other: Self) -> Result<Self, &'static str>;
    fn sub(self, other: Self) -> Result<Self, &'static str>;
    fn mul(self, other: Self) -> Result<Self, &'static str>;
    /// Integer floor division or float division.
    fn div(self, other: Self) -> Result<Self, &'static str>;
    fn neg(self) -> Result<Self, &'static str>;
    fn abs(self) -> Result<Self, &'static str>;
    fn zero() -> Self {
        Self::default()
    }
    /// `add`, `sub` and `mul` without the per-element finiteness check; the kernels then call
    /// `first_nonfinite` once on the finished result. Integers check overflow as usual.
    #[inline]
    fn add_raw(self, other: Self) -> Result<Self, &'static str> {
        self.add(other)
    }
    #[inline]
    fn sub_raw(self, other: Self) -> Result<Self, &'static str> {
        self.sub(other)
    }
    #[inline]
    fn mul_raw(self, other: Self) -> Result<Self, &'static str> {
        self.mul(other)
    }
    /// Whether a result of the `_raw` operations is acceptable (always true for integers).
    #[inline]
    fn acceptable(self) -> bool {
        true
    }
    /// The first element of a result produced by the `_raw` operations that is not finite.
    fn first_nonfinite(_items: &[Self]) -> Option<usize> {
        None
    }
    /// How many low bytes of `radix_key` carry order information.
    const KEY_BYTES: usize;
    /// An unsigned key whose natural order is the order of the values. Equal values, and the
    /// two zeros of a float, share a key. Elements are finite on entry.
    fn radix_key(self) -> u64;
}

pub(crate) const OVERFLOW: &str = "R_ARRAY_OVERFLOW";
pub(crate) const DIV_ZERO: &str = "R_DIV_ZERO";
pub(crate) const NONFINITE: &str = "R_FLOAT_NONFINITE";

macro_rules! integer_numeric {
    ($($ty:ty),*) => {$(
        impl Numeric for $ty {
            fn add(self, other: Self) -> Result<Self, &'static str> {
                self.checked_add(other).ok_or(OVERFLOW)
            }
            fn sub(self, other: Self) -> Result<Self, &'static str> {
                self.checked_sub(other).ok_or(OVERFLOW)
            }
            fn mul(self, other: Self) -> Result<Self, &'static str> {
                self.checked_mul(other).ok_or(OVERFLOW)
            }
            fn div(self, other: Self) -> Result<Self, &'static str> {
                if other == 0 {
                    return Err(DIV_ZERO);
                }
                let quotient = self.checked_div(other).ok_or(OVERFLOW)?;
                // Round toward negative infinity, as `//` does.
                #[allow(unused_comparisons)]
                let adjust = (self % other != 0) && ((self < 0) != (other < 0));
                if adjust {
                    quotient.checked_sub(1).ok_or(OVERFLOW)
                } else {
                    Ok(quotient)
                }
            }
            fn neg(self) -> Result<Self, &'static str> {
                (0 as $ty).checked_sub(self).ok_or(OVERFLOW)
            }
            fn abs(self) -> Result<Self, &'static str> {
                #[allow(unused_comparisons)]
                if self < 0 { Numeric::neg(self) } else { Ok(self) }
            }
            const KEY_BYTES: usize = size_of::<$ty>();
            #[inline]
            #[allow(clippy::unnecessary_cast)]
            fn radix_key(self) -> u64 {
                let mask = u64::MAX >> (64 - <$ty>::BITS);
                // Signed values are sign-extended by `as u64`; flipping the type's own sign bit
                // moves the negatives below the non-negatives. Unsigned values need no flip.
                let flip = if <$ty>::MIN != 0 { 1u64 << (<$ty>::BITS - 1) } else { 0 };
                ((self as u64) ^ flip) & mask
            }
        }
    )*};
}
integer_numeric!(i8, i16, i32, i64, u8, u16, u32, u64);

macro_rules! float_numeric {
    ($($ty:ty),*) => {$(
        impl Numeric for $ty {
            fn add(self, other: Self) -> Result<Self, &'static str> {
                finite(self + other)
            }
            fn sub(self, other: Self) -> Result<Self, &'static str> {
                finite(self - other)
            }
            fn mul(self, other: Self) -> Result<Self, &'static str> {
                finite(self * other)
            }
            fn div(self, other: Self) -> Result<Self, &'static str> {
                if other == 0.0 {
                    return Err(DIV_ZERO);
                }
                finite(self / other)
            }
            fn neg(self) -> Result<Self, &'static str> {
                Ok(-self)
            }
            fn abs(self) -> Result<Self, &'static str> {
                Ok(self.abs())
            }
            #[inline]
            fn add_raw(self, other: Self) -> Result<Self, &'static str> {
                Ok(self + other)
            }
            #[inline]
            fn sub_raw(self, other: Self) -> Result<Self, &'static str> {
                Ok(self - other)
            }
            #[inline]
            fn mul_raw(self, other: Self) -> Result<Self, &'static str> {
                Ok(self * other)
            }
            #[inline]
            fn acceptable(self) -> bool {
                self.is_finite()
            }
            fn first_nonfinite(items: &[Self]) -> Option<usize> {
                if items.iter().all(|item| item.is_finite()) {
                    None
                } else {
                    items.iter().position(|item| !item.is_finite())
                }
            }
            const KEY_BYTES: usize = size_of::<$ty>();
            #[inline]
            #[allow(clippy::unnecessary_cast)]
            fn radix_key(self) -> u64 {
                // `x + 0.0` turns -0.0 into 0.0, so the two zeros share a key (as they compare
                // equal) and keep their input order.
                let bits = (self + 0.0).to_bits() as u64;
                let sign = 1u64 << (size_of::<$ty>() * 8 - 1);
                if bits & sign != 0 {
                    !bits & (sign | (sign - 1))
                } else {
                    bits | sign
                }
            }
        }
    )*};
}
float_numeric!(f32, f64);

#[inline]
fn finite<T: Into<f64> + Copy>(value: T) -> Result<T, &'static str> {
    if value.into().is_finite() {
        Ok(value)
    } else {
        Err(NONFINITE)
    }
}

pub(crate) fn element_error(
    code: &'static str,
    what: &str,
    element: ElementType,
    index: usize,
) -> ArrayError {
    let message = match code {
        OVERFLOW => format!("{what} overflows {} at element {index}", element.name()),
        DIV_ZERO => format!("{what} divides by zero at element {index}"),
        NONFINITE => format!("{what} is not finite at element {index}"),
        _ => format!("{what} failed at element {index}"),
    };
    (code, message)
}

/// The broadcast shape of two shapes (NumPy rules), or `R_ARRAY_SHAPE`.
fn broadcast_shape(left: &[usize], right: &[usize]) -> Result<Vec<usize>, ArrayError> {
    let rank = left.len().max(right.len());
    let mut shape = vec![0; rank];
    for (axis, slot) in shape.iter_mut().enumerate() {
        let l = axis
            .checked_sub(rank - left.len())
            .map_or(1, |index| left[index]);
        let r = axis
            .checked_sub(rank - right.len())
            .map_or(1, |index| right[index]);
        *slot = if l == r || r == 1 {
            l
        } else if l == 1 {
            r
        } else {
            return error(
                "R_ARRAY_SHAPE",
                format!("shapes {left:?} and {right:?} do not broadcast"),
            );
        };
    }
    Ok(shape)
}

/// Strides of `shape` laid out inside `out` (0 on broadcast axes).
fn broadcast_strides(shape: &[usize], out: &[usize]) -> Vec<usize> {
    let mut strides = vec![0; out.len()];
    let offset = out.len() - shape.len();
    let mut stride = 1;
    for axis in (0..shape.len()).rev() {
        strides[offset + axis] = if shape[axis] == 1 { 0 } else { stride };
        stride *= shape[axis];
    }
    strides
}

/// Applies `f` elementwise with broadcasting.
fn zip_with<A: Element, B: Element, R: Element>(
    left: &ArrayValue,
    right: &ArrayValue,
    charge: &mut Charge<'_>,
    what: &str,
    f: impl Fn(A, B) -> Result<R, &'static str>,
) -> Result<Value, ArrayError> {
    let a = A::items(&left.data);
    let b = B::items(&right.data);
    let shape = if left.shape == right.shape {
        left.shape.clone()
    } else {
        broadcast_shape(&left.shape, &right.shape)?
    };
    let size = shape_size(&shape).ok_or(("R_ARRAY_SHAPE", "shape is too large".to_string()))?;
    charge(array_bytes(R::TYPE, shape.len(), size))?;
    let mut out = Vec::with_capacity(size);
    let fail = |code, index| element_error(code, what, R::TYPE, index);
    if left.shape == right.shape {
        for (index, (x, y)) in a.iter().zip(b).enumerate() {
            out.push(f(*x, *y).map_err(|code| fail(code, index))?);
        }
    } else if b.len() == 1 && left.shape == shape {
        let y = b[0];
        for (index, x) in a.iter().enumerate() {
            out.push(f(*x, y).map_err(|code| fail(code, index))?);
        }
    } else if a.len() == 1 && right.shape == shape {
        let x = a[0];
        for (index, y) in b.iter().enumerate() {
            out.push(f(x, *y).map_err(|code| fail(code, index))?);
        }
    } else {
        let left_strides = broadcast_strides(&left.shape, &shape);
        let right_strides = broadcast_strides(&right.shape, &shape);
        let rank = shape.len();
        let mut counter = vec![0usize; rank];
        let (mut li, mut ri) = (0usize, 0usize);
        for index in 0..size {
            out.push(f(a[li], b[ri]).map_err(|code| fail(code, index))?);
            for axis in (0..rank).rev() {
                counter[axis] += 1;
                li += left_strides[axis];
                ri += right_strides[axis];
                if counter[axis] < shape[axis] {
                    break;
                }
                li -= left_strides[axis] * shape[axis];
                ri -= right_strides[axis] * shape[axis];
                counter[axis] = 0;
            }
        }
    }
    finish(shape, out)
}

/// `zip_with` for an operation that cannot fail (comparisons and boolean logic). With no error
/// to test for after each element the loop is one the compiler vectorizes, and a large result is
/// filled on several threads. Operands whose shapes need broadcasting go through `zip_with`.
fn zip_pure<A: Element, R: Element>(
    left: &ArrayValue,
    right: &ArrayValue,
    charge: &mut Charge<'_>,
    what: &str,
    f: impl Fn(A, A) -> R + Sync,
) -> Result<Value, ArrayError> {
    let a = A::items(&left.data);
    let b = A::items(&right.data);
    let same = left.shape == right.shape;
    let scalar_right = !same && right.shape.is_empty();
    if !same && !scalar_right {
        return zip_with(left, right, charge, what, |x: A, y: A| Ok(f(x, y)));
    }
    charge(array_bytes(R::TYPE, left.shape.len(), a.len()))?;
    let out = collect_chunks::<R, ()>(a.len(), threads_for_elements(a.len()), |offset, chunk| {
        if same {
            let end = offset + chunk.len();
            for ((slot, x), y) in chunk.iter_mut().zip(&a[offset..end]).zip(&b[offset..end]) {
                slot.write(f(*x, *y));
            }
        } else {
            let y = b[0];
            for (slot, x) in chunk.iter_mut().zip(&a[offset..]) {
                slot.write(f(*x, y));
            }
        }
        Ok(())
    })
    .expect("an operation that cannot fail");
    finish(left.shape.clone(), out)
}

fn map<A: Element, R: Element>(
    array: &ArrayValue,
    charge: &mut Charge<'_>,
    what: &str,
    f: impl Fn(A) -> Result<R, ArrayError> + Sync,
) -> Result<Value, ArrayError> {
    let items = A::items(&array.data);
    charge(array_bytes(R::TYPE, array.shape.len(), items.len()))?;
    let threads = threads_for_elements(items.len());
    if threads > 1 {
        let out = collect_chunks(items.len(), threads, |offset, chunk| {
            for (i, (slot, item)) in chunk.iter_mut().zip(&items[offset..]).enumerate() {
                slot.write(f(*item).map_err(|(code, message)| {
                    if message.is_empty() {
                        element_error(code, what, R::TYPE, offset + i)
                    } else {
                        (code, message)
                    }
                })?);
            }
            Ok(())
        })?;
        return finish(array.shape.clone(), out);
    }
    let mut out = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        out.push(f(*item).map_err(|(code, message)| {
            if message.is_empty() {
                element_error(code, what, R::TYPE, index)
            } else {
                (code, message)
            }
        })?);
    }
    finish(array.shape.clone(), out)
}

/// Whether `value` is an array of `shape` that nothing else holds, so a kernel may overwrite
/// its buffer with the result.
fn reusable(value: &Value, shape: &[usize]) -> bool {
    matches!(value, Value::Array(array) if Shared::strong_count(array) == 1 && array.shape == shape)
}

/// `map` that overwrites the operand's buffer when nothing else holds it.
fn map_owned<T: Element>(
    args: &mut [Value],
    charge: &mut Charge<'_>,
    what: &str,
    f: impl Fn(T) -> Result<T, ArrayError> + Sync,
) -> Result<Value, ArrayError> {
    let shape = array_arg(args, 0)?.shape.clone();
    if !reusable(&args[0], &shape) {
        return map(array_arg(args, 0)?, charge, what, f);
    }
    let Value::Array(mut owned) = std::mem::replace(&mut args[0], Value::Unit) else {
        unreachable!("checked by reusable")
    };
    let target = Shared::get_mut(&mut owned).expect("a unique array");
    let items = T::items_mut(&mut target.data);
    let threads = threads_for_elements(items.len());
    if threads > 1 {
        for_each_chunk_mut(items, threads, |offset, chunk| {
            for (i, slot) in chunk.iter_mut().enumerate() {
                *slot = f(*slot).map_err(|(code, message)| {
                    if message.is_empty() {
                        element_error(code, what, T::TYPE, offset + i)
                    } else {
                        (code, message)
                    }
                })?;
            }
            Ok(())
        })?;
        return Ok(Value::Array(owned));
    }
    for (index, slot) in items.iter_mut().enumerate() {
        *slot = f(*slot).map_err(|(code, message)| {
            if message.is_empty() {
                element_error(code, what, T::TYPE, index)
            } else {
                (code, message)
            }
        })?;
    }
    Ok(Value::Array(owned))
}

/// Same-type arithmetic with broadcasting. When an operand is an unshared array already of the
/// result's shape, its buffer receives the result; float results are checked for finiteness
/// once, after the loop. `f` is one of the `_raw` operations (`raw` is true) when it leaves
/// that check to the loop's end, and a checked operation (division, minimum, maximum) when
/// each result is already known to be acceptable.
fn zip_numeric<T: Numeric>(
    args: &mut [Value],
    scalar: Option<ArrayValue>,
    charge: &mut Charge<'_>,
    what: &str,
    raw: bool,
    f: impl Fn(T, T) -> Result<T, &'static str> + Sync,
) -> Result<Value, ArrayError> {
    let (reuse, shape) = {
        let left = array_arg(args, 0)?;
        let right = match &scalar {
            Some(scalar) => scalar,
            None => array_arg(args, 1)?,
        };
        let shape = if left.shape == right.shape {
            left.shape.clone()
        } else {
            broadcast_shape(&left.shape, &right.shape)?
        };
        let fits = |other: &ArrayValue| other.shape == shape || other.size() == 1;
        let reuse = if reusable(&args[0], &shape) && fits(right) {
            Some(0)
        } else if scalar.is_none() && reusable(&args[1], &shape) && fits(left) {
            Some(1)
        } else {
            None
        };
        (reuse, shape)
    };
    let Some(which) = reuse else {
        let left = array_arg(args, 0)?;
        let right = match &scalar {
            Some(scalar) => scalar,
            None => array_arg(args, 1)?,
        };
        if left.shape == right.shape {
            charge(array_bytes(T::TYPE, shape.len(), left.size()))?;
            let fail = |code, index| element_error(code, what, T::TYPE, index);
            let threads = threads_for_elements(left.size());
            if threads > 1 {
                let operands = Operands::Pair(T::items(&left.data), T::items(&right.data));
                return zip_allocating(shape, operands, threads, &f, fail);
            }
            let mut out: Vec<T> = Vec::with_capacity(left.size());
            let mut unacceptable = false;
            for (index, (x, y)) in T::items(&left.data)
                .iter()
                .zip(T::items(&right.data))
                .enumerate()
            {
                let value = f(*x, *y).map_err(|code| fail(code, index))?;
                unacceptable |= !value.acceptable();
                out.push(value);
            }
            if unacceptable {
                if let Some(index) = T::first_nonfinite(&out) {
                    return Err(fail(NONFINITE, index));
                }
            }
            return finish(shape, out);
        }
        let threads = threads_for_elements(shape_size(&shape).unwrap_or(0));
        if threads > 1 {
            let operands = if right.size() == 1 && left.shape == shape {
                Some(Operands::ScalarRight(
                    T::items(&left.data),
                    T::items(&right.data)[0],
                ))
            } else if left.size() == 1 && right.shape == shape {
                Some(Operands::ScalarLeft(
                    T::items(&left.data)[0],
                    T::items(&right.data),
                ))
            } else {
                None
            };
            if let Some(operands) = operands {
                charge(array_bytes(
                    T::TYPE,
                    shape.len(),
                    shape_size(&shape).unwrap_or(0),
                ))?;
                let fail = |code, index| element_error(code, what, T::TYPE, index);
                return zip_allocating(shape, operands, threads, &f, fail);
            }
        }
        let result = zip_with(left, right, charge, what, &f)?;
        if let (true, Value::Array(array)) = (raw, &result) {
            if let Some(index) = T::first_nonfinite(T::items(&array.data)) {
                return Err(element_error(NONFINITE, what, T::TYPE, index));
            }
        }
        return Ok(result);
    };
    let Value::Array(mut owned) = std::mem::replace(&mut args[which], Value::Unit) else {
        unreachable!("checked by reusable")
    };
    let other = match (&scalar, which) {
        (Some(scalar), _) => scalar,
        (None, 0) => array_arg(args, 1)?,
        (None, _) => array_arg(args, 0)?,
    };
    let other = T::items(&other.data);
    let target = Shared::get_mut(&mut owned).expect("a unique array");
    let items = T::items_mut(&mut target.data);
    debug_assert_eq!(shape_size(&shape), Some(items.len()));
    let fail = |code, index| element_error(code, what, T::TYPE, index);
    let apply = |x: T, y: T| if which == 0 { f(x, y) } else { f(y, x) };
    // Finiteness is accumulated without branching so the loop stays tight; only a result
    // that failed it is searched for the offending element.
    let threads = threads_for_elements(items.len());
    let mut unacceptable = false;
    if threads > 1 {
        let flag = std::sync::atomic::AtomicBool::new(false);
        let other_whole = other.len() == items.len();
        let y = other.first().copied().unwrap_or_default();
        for_each_chunk_mut(&mut *items, threads, |offset, chunk| {
            let mut bad = false;
            let result = (|| {
                if other_whole {
                    for (i, (slot, y)) in chunk.iter_mut().zip(&other[offset..]).enumerate() {
                        let value = apply(*slot, *y).map_err(|code| (code, offset + i))?;
                        bad |= !value.acceptable();
                        *slot = value;
                    }
                } else {
                    for (i, slot) in chunk.iter_mut().enumerate() {
                        let value = apply(*slot, y).map_err(|code| (code, offset + i))?;
                        bad |= !value.acceptable();
                        *slot = value;
                    }
                }
                Ok(())
            })();
            if bad {
                flag.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            result
        })
        .map_err(|(code, index)| fail(code, index))?;
        unacceptable = flag.load(std::sync::atomic::Ordering::Relaxed);
    } else if other.len() == items.len() {
        for (index, (slot, y)) in items.iter_mut().zip(other).enumerate() {
            let value = apply(*slot, *y).map_err(|code| fail(code, index))?;
            unacceptable |= !value.acceptable();
            *slot = value;
        }
    } else {
        let y = other[0];
        for (index, slot) in items.iter_mut().enumerate() {
            let value = apply(*slot, y).map_err(|code| fail(code, index))?;
            unacceptable |= !value.acceptable();
            *slot = value;
        }
    }
    if unacceptable {
        if let Some(index) = T::first_nonfinite(items) {
            return Err(fail(NONFINITE, index));
        }
    }
    Ok(Value::Array(owned))
}

/// The threaded allocating path of `zip_numeric`: the result is built chunk by chunk and,
/// when any result was not finite, searched once for the first such element.
fn zip_allocating<T: Numeric>(
    shape: Vec<usize>,
    operands: Operands<'_, T>,
    threads: usize,
    f: &(impl Fn(T, T) -> Result<T, &'static str> + Sync),
    fail: impl Fn(&'static str, usize) -> ArrayError,
) -> Result<Value, ArrayError> {
    let size = shape_size(&shape).unwrap_or(0);
    let unacceptable = std::sync::atomic::AtomicBool::new(false);
    let out = collect_chunks(size, threads, |offset, chunk| {
        fill_zipped(operands, offset, chunk, f, &unacceptable)
    })
    .map_err(|(code, index)| fail(code, index))?;
    if unacceptable.load(std::sync::atomic::Ordering::Relaxed) {
        if let Some(index) = T::first_nonfinite(&out) {
            return Err(fail(NONFINITE, index));
        }
    }
    finish(shape, out)
}

fn scalar_array<T: Element>(value: &Value) -> Result<ArrayValue, ArrayError> {
    ArrayValue::new(vec![], T::wrap(vec![T::from_value(value)?]))
}

fn arithmetic<T: Numeric>(
    function: ArrayFunction,
    args: &mut [Value],
    charge: &mut Charge<'_>,
) -> Result<Value, ArrayError> {
    use ArrayFunction::*;
    let scalar = match function {
        AddScalar | SubScalar | MulScalar | DivScalar => Some(scalar_array::<T>(&args[1])?),
        _ => None,
    };
    let name = function.static_guest_name();
    match function {
        Add | AddScalar => zip_numeric(args, scalar, charge, name, true, T::add_raw),
        Sub | SubScalar => zip_numeric(args, scalar, charge, name, true, T::sub_raw),
        Mul | MulScalar => zip_numeric(args, scalar, charge, name, true, T::mul_raw),
        Div | DivScalar => zip_numeric(args, scalar, charge, name, false, T::div),
        Minimum => zip_numeric(args, scalar, charge, name, false, |x: T, y: T| {
            Ok(if y < x { y } else { x })
        }),
        Maximum => zip_numeric(args, scalar, charge, name, false, |x: T, y: T| {
            Ok(if y > x { y } else { x })
        }),
        _ => unreachable!("arithmetic dispatch"),
    }
}

fn compare<T: Element>(
    function: ArrayFunction,
    args: &[Value],
    charge: &mut Charge<'_>,
) -> Result<Value, ArrayError> {
    use ArrayFunction::*;
    let left = array_arg(args, 0)?;
    let scalar;
    let right = match function {
        EqScalar | NeScalar | LtScalar | LeScalar | GtScalar | GeScalar => {
            scalar = scalar_array::<T>(&args[1])?;
            &scalar
        }
        _ => array_arg(args, 1)?,
    };
    let name = function.static_guest_name();
    // One call per operator, so each comparison is compiled into its own loop.
    match function {
        Eq | EqScalar => zip_pure(left, right, charge, name, |x: T, y: T| x == y),
        Ne | NeScalar => zip_pure(left, right, charge, name, |x: T, y: T| x != y),
        Lt | LtScalar => zip_pure(left, right, charge, name, |x: T, y: T| x < y),
        Le | LeScalar => zip_pure(left, right, charge, name, |x: T, y: T| x <= y),
        Gt | GtScalar => zip_pure(left, right, charge, name, |x: T, y: T| x > y),
        Ge | GeScalar => zip_pure(left, right, charge, name, |x: T, y: T| x >= y),
        _ => unreachable!("comparison dispatch"),
    }
}

fn math_function(function: ArrayFunction) -> Option<MathFunction> {
    use ArrayFunction::*;
    Some(match function {
        Exp => MathFunction::Exp,
        Log => MathFunction::Ln,
        Log10 => MathFunction::Log10,
        Log2 => MathFunction::Log2,
        Sin => MathFunction::Sin,
        Cos => MathFunction::Cos,
        Tan => MathFunction::Tan,
        Asin => MathFunction::Asin,
        Acos => MathFunction::Acos,
        Atan => MathFunction::Atan,
        Sinh => MathFunction::Sinh,
        Cosh => MathFunction::Cosh,
        Tanh => MathFunction::Tanh,
        Floor => MathFunction::Floor,
        Ceil => MathFunction::Ceil,
        Round => MathFunction::Round,
        Pow => MathFunction::Pow,
        _ => return None,
    })
}

fn float_math<T: Element>(
    function: ArrayFunction,
    args: &mut [Value],
    charge: &mut Charge<'_>,
) -> Result<Value, ArrayError> {
    array_arg(args, 0)?;
    let exponent = if function == ArrayFunction::Pow {
        float_arg(args, 1)?
    } else {
        0.0
    };
    let math = math_function(function);
    let name = function.static_guest_name();
    map_owned(args, charge, name, |x: T| {
        let x = x.to_f64();
        let result = match math {
            Some(math) => crate::apply_math(math, x, exponent)
                .map(|value| value.get())
                .map_err(|(code, message)| (code, format!("{name}: {message}")))?,
            None if x < 0.0 => {
                return error("R_MATH_DOMAIN", format!("{name} of a negative value"));
            }
            None => x.sqrt(),
        };
        T::from_float(result).ok_or((NONFINITE, String::new()))
    })
}

fn logic(
    function: ArrayFunction,
    args: &[Value],
    charge: &mut Charge<'_>,
) -> Result<Value, ArrayError> {
    use ArrayFunction::*;
    let left = array_arg(args, 0)?;
    let items = bool::items(&left.data);
    match function {
        And => zip_pure(
            left,
            array_arg(args, 1)?,
            charge,
            "array_and",
            |x: bool, y: bool| x & y,
        ),
        Or => zip_pure(
            left,
            array_arg(args, 1)?,
            charge,
            "array_or",
            |x: bool, y: bool| x | y,
        ),
        Not => map(left, charge, "array_not", |x: bool| Ok(!x)),
        Any => Ok(Value::Bool(items.iter().any(|item| *item))),
        All => Ok(Value::Bool(items.iter().all(|item| *item))),
        Count => Ok(Value::Int(BigInt::from_usize(
            items.iter().filter(|item| **item).count(),
        ))),
        _ => unreachable!("logic dispatch"),
    }
}

fn select<T: Element>(
    function: ArrayFunction,
    args: &[Value],
    charge: &mut Charge<'_>,
) -> Result<Value, ArrayError> {
    if function == ArrayFunction::Where {
        let mask = array_arg(args, 0)?;
        let a = array_arg(args, 1)?;
        let b = array_arg(args, 2)?;
        if mask.shape != a.shape || a.shape != b.shape {
            return error(
                "R_ARRAY_SHAPE",
                format!(
                    "array_where needs equal shapes, got {:?}, {:?} and {:?}",
                    mask.shape, a.shape, b.shape
                ),
            );
        }
        let flags = bool::items(&mask.data);
        let (a_items, b_items) = (T::items(&a.data), T::items(&b.data));
        charge(array_bytes(T::TYPE, a.shape.len(), flags.len()))?;
        let out = collect_chunks::<T, ()>(
            flags.len(),
            threads_for_elements(flags.len()),
            |offset, chunk| {
                let end = offset + chunk.len();
                let pairs = a_items[offset..end].iter().zip(&b_items[offset..end]);
                for ((slot, flag), (x, y)) in chunk.iter_mut().zip(&flags[offset..end]).zip(pairs) {
                    slot.write(if *flag { *x } else { *y });
                }
                Ok(())
            },
        )
        .expect("a selection cannot fail");
        return finish(a.shape.clone(), out);
    }
    let array = array_arg(args, 0)?;
    let mask = array_arg(args, 1)?;
    if mask.shape != array.shape {
        return error(
            "R_ARRAY_SHAPE",
            format!(
                "array_filter needs a mask of shape {:?}, got {:?}",
                array.shape, mask.shape
            ),
        );
    }
    let flags = bool::items(&mask.data);
    let count = flags.iter().filter(|flag| **flag).count();
    charge(array_bytes(T::TYPE, 1, count))?;
    let items = T::items(&array.data);
    let Some(first) = items.first() else {
        return finish(vec![0], Vec::<T>::new());
    };
    // Branch-free compaction: every item is written to the next free slot and the slot only
    // advances for a kept item, so a mask with no pattern costs no branch mispredictions. One
    // spare slot takes the write of a dropped item at the end.
    let mut out = vec![*first; count + 1];
    let mut next = 0;
    for (item, flag) in items.iter().zip(flags) {
        out[next] = *item;
        next += usize::from(*flag);
    }
    out.truncate(count);
    finish(vec![count], out)
}

/// An exact integer accumulator that widens to `BigInt` only when 128 bits overflow.
#[derive(Default)]
struct ExactSum {
    small: i128,
    big: Option<BigInt>,
}

fn big_of(value: i128) -> BigInt {
    match i64::try_from(value) {
        Ok(small) => BigInt::from_i64(small),
        Err(_) => BigInt::parse(&value.to_string()).expect("decimal digits parse"),
    }
}

impl ExactSum {
    fn add(&mut self, value: i128) {
        match self.small.checked_add(value) {
            Some(sum) => self.small = sum,
            None => {
                let big = self.big.take().unwrap_or_else(BigInt::zero);
                self.big = Some(&(&big + &big_of(self.small)) + &big_of(value));
                self.small = 0;
            }
        }
    }
    fn value(self) -> BigInt {
        match self.big {
            Some(big) => &big + &big_of(self.small),
            None => big_of(self.small),
        }
    }
}

/// Pairwise summation in f64, for accuracy on long arrays.
pub(crate) fn pairwise_sum<T: Element>(items: &[T]) -> f64 {
    if items.len() < 8 {
        return items.iter().fold(0.0, |total, item| total + item.to_f64());
    }
    if items.len() <= 128 {
        // Eight independent running sums (the block NumPy uses), so the additions do not wait
        // on one another. The order of the additions is fixed, so the result is repeatable.
        let mut lanes = [0.0f64; 8];
        let mut chunks = items.chunks_exact(8);
        for chunk in &mut chunks {
            for (lane, item) in lanes.iter_mut().zip(chunk) {
                *lane += item.to_f64();
            }
        }
        let mut total = ((lanes[0] + lanes[1]) + (lanes[2] + lanes[3]))
            + ((lanes[4] + lanes[5]) + (lanes[6] + lanes[7]));
        for item in chunks.remainder() {
            total += item.to_f64();
        }
        return total;
    }
    let middle = items.len() / 2;
    pairwise_sum(&items[..middle]) + pairwise_sum(&items[middle..])
}

fn empty_error(name: &str) -> ArrayError {
    ("R_ARRAY_EMPTY", format!("{name} of an empty array"))
}

fn reduce<T: Element>(function: ArrayFunction, args: &[Value]) -> Result<Value, ArrayError> {
    use ArrayFunction::*;
    let array = array_arg(args, 0)?;
    let items = T::items(&array.data);
    let name = function.static_guest_name();
    match function {
        Sum if T::TYPE.is_integer() => {
            let mut sum = ExactSum::default();
            for item in items {
                sum.add(item.to_int().expect("integer element"));
            }
            Ok(Value::Int(sum.value()))
        }
        Sum => float_value(pairwise_sum(items)),
        Prod if T::TYPE.is_integer() => {
            let mut small: Option<i128> = Some(1);
            let mut big = BigInt::one();
            for item in items {
                let value = item.to_int().expect("integer element");
                small = match small {
                    Some(product) => match product.checked_mul(value) {
                        Some(product) => Some(product),
                        None => {
                            big = &big_of(product) * &big_of(value);
                            None
                        }
                    },
                    None => {
                        big = &big * &big_of(value);
                        None
                    }
                };
            }
            Ok(Value::Int(small.map(big_of).unwrap_or(big)))
        }
        Prod => float_value(items.iter().map(|item| item.to_f64()).product()),
        Min | Max | Argmin | Argmax => {
            let Some(first) = items.first() else {
                return Err(empty_error(name));
            };
            let (mut best, mut best_index) = (*first, 0usize);
            let lower = matches!(function, Min | Argmin);
            for (index, item) in items.iter().enumerate().skip(1) {
                if (lower && *item < best) || (!lower && *item > best) {
                    best = *item;
                    best_index = index;
                }
            }
            Ok(match function {
                Min | Max => best.to_value(),
                _ => Value::Int(BigInt::from_usize(best_index)),
            })
        }
        Mean | Var | Std => {
            if items.is_empty() {
                return Err(empty_error(name));
            }
            let count = items.len() as f64;
            let mean = pairwise_sum(items) / count;
            if function == Mean {
                return float_value(mean);
            }
            let deviations: Vec<f64> = items
                .iter()
                .map(|item| {
                    let deviation = item.to_f64() - mean;
                    deviation * deviation
                })
                .collect();
            let variance = pairwise_sum(&deviations) / count;
            float_value(if function == Var {
                variance
            } else {
                variance.sqrt()
            })
        }
        _ => unreachable!("reduction dispatch"),
    }
}

fn axis_parts(
    array: &ArrayValue,
    axis: i128,
) -> Result<(usize, usize, usize, Vec<usize>), ArrayError> {
    let rank = array.shape.len();
    let axis = usize::try_from(axis)
        .ok()
        .filter(|axis| *axis < rank)
        .ok_or_else(|| {
            (
                "R_ARRAY_SHAPE",
                format!("axis {axis} is outside a rank-{rank} array"),
            )
        })?;
    let outer: usize = array.shape[..axis].iter().product();
    let extent = array.shape[axis];
    let inner: usize = array.shape[axis + 1..].iter().product();
    let mut shape = array.shape.clone();
    shape.remove(axis);
    Ok((outer, extent, inner, shape))
}

fn reduce_axis<T: Numeric>(
    function: ArrayFunction,
    args: &[Value],
    charge: &mut Charge<'_>,
) -> Result<Value, ArrayError> {
    use ArrayFunction::*;
    let array = array_arg(args, 0)?;
    let (outer, extent, inner, shape) = axis_parts(array, int_arg(args, 1)?)?;
    let items = T::items(&array.data);
    let size = outer * inner;
    let name = function.static_guest_name();
    if extent == 0 && size > 0 && function != SumAxis {
        return Err(empty_error(name));
    }
    let at = |o: usize, k: usize, i: usize| items[(o * extent + k) * inner + i];
    if function == MeanAxis {
        charge(array_bytes(ElementType::F64, shape.len(), size))?;
        let mut out = Vec::with_capacity(size);
        for o in 0..outer {
            for i in 0..inner {
                let sum = (0..extent).fold(0.0, |total, k| total + at(o, k, i).to_f64());
                let mean = sum / extent as f64;
                if !mean.is_finite() {
                    return Err((
                        NONFINITE,
                        format!(
                            "array_mean_axis is not finite at output index {}",
                            o * inner + i
                        ),
                    ));
                }
                out.push(mean);
            }
        }
        return finish(shape, out);
    }
    charge(array_bytes(T::TYPE, shape.len(), size))?;
    let mut out = Vec::with_capacity(size);
    for o in 0..outer {
        for i in 0..inner {
            let mut accumulator = if function == SumAxis {
                T::zero()
            } else {
                at(o, 0, i)
            };
            let start = usize::from(function != SumAxis);
            for k in start..extent {
                let item = at(o, k, i);
                accumulator = match function {
                    SumAxis => accumulator
                        .add(item)
                        .map_err(|code| element_error(code, name, T::TYPE, o * inner + i))?,
                    MinAxis if item < accumulator => item,
                    MaxAxis if item > accumulator => item,
                    _ => accumulator,
                };
            }
            out.push(accumulator);
        }
    }
    finish(shape, out)
}

/// Arrays at least this long are ordered with the radix sort; shorter ones keep the
/// comparison sort.
pub(crate) const RADIX_MIN_LEN: usize = 1024;

/// The byte positions (as shifts) at which the keys of `keys` differ, with each position's
/// 256-bucket counts. A position whose byte is the same for every element is skipped.
/// The histograms (`KEY_BYTES` of 256 counts each) are charged before they are allocated.
fn radix_passes<T: Numeric>(
    len: usize,
    charge: &mut Charge<'_>,
    held: &mut usize,
    mut keys: impl FnMut(&mut dyn FnMut(u64)),
) -> Result<Vec<(u32, [usize; 256])>, ArrayError> {
    hold(charge, held, T::KEY_BYTES * size_of::<[usize; 256]>())?;
    let mut counts = vec![[0usize; 256]; T::KEY_BYTES];
    keys(&mut |key| {
        for (byte, count) in counts.iter_mut().enumerate() {
            count[((key >> (byte * 8)) & 0xff) as usize] += 1;
        }
    });
    Ok(counts
        .into_iter()
        .enumerate()
        .filter(|(_, count)| !count.contains(&len))
        .map(|(byte, count)| (byte as u32 * 8, count))
        .collect())
}

/// Turns bucket counts into the starting offset of each bucket.
fn radix_offsets(count: &[usize; 256]) -> [usize; 256] {
    let mut offsets = [0usize; 256];
    let mut running = 0;
    for (offset, &c) in offsets.iter_mut().zip(count) {
        *offset = running;
        running += c;
    }
    offsets
}

/// The elements in ascending order; equal elements keep their input order. Stable least
/// significant digit radix sort, eight bits per pass. The second buffer and the output are
/// charged before they are allocated.
fn radix_sort_stable<T: Numeric>(
    items: &[T],
    charge: &mut Charge<'_>,
    held: &mut usize,
) -> Result<Vec<T>, ArrayError> {
    let len = items.len();
    let passes = radix_passes::<T>(len, charge, held, |each| {
        items.iter().for_each(|item| each(item.radix_key()))
    })?;
    // The first buffer is allocated before the second is charged, so the command line's
    // refill from live memory sees it and the two buffers are charged together.
    hold(charge, held, array_bytes(T::TYPE, 1, len))?;
    let mut from = items.to_vec();
    charge(array_bytes(T::TYPE, 1, len))?;
    let mut to = vec![T::default(); len];
    for (shift, count) in passes {
        let mut offsets = radix_offsets(&count);
        for item in &from {
            let digit = ((item.radix_key() >> shift) & 0xff) as usize;
            to[offsets[digit]] = *item;
            offsets[digit] += 1;
        }
        std::mem::swap(&mut from, &mut to);
    }
    Ok(from)
}

/// The input positions that put the elements in ascending order; equal elements keep their
/// input order. Holds one scratch buffer of eight bytes per element and charges the output, so
/// the whole sort is charged what the comparison sort was: sixteen bytes per element. The final
/// buffer is the output itself.
///
/// Types of at most four key bytes sort (key, position) packed in one `u64`, so no pass reads
/// the elements; the rest sort the positions and read each key from the elements.
pub(crate) fn radix_argsort_stable<T: Numeric>(
    items: &[T],
    charge: &mut Charge<'_>,
    held: &mut usize,
) -> Result<Vec<i64>, ArrayError> {
    let len = items.len();
    let passes = radix_passes::<T>(len, charge, held, |each| {
        items.iter().for_each(|item| each(item.radix_key()))
    })?;
    // The first buffer is allocated before the second is charged (see `radix_sort_stable`).
    hold(charge, held, array_bytes(ElementType::I64, 1, len))?;
    if T::KEY_BYTES <= 4 && len <= u32::MAX as usize {
        let mut from: Vec<u64> = items
            .iter()
            .enumerate()
            .map(|(index, item)| (item.radix_key() << 32) | index as u64)
            .collect();
        charge(array_bytes(ElementType::I64, 1, len))?;
        let mut to = vec![0u64; len];
        for (shift, count) in passes {
            let shift = shift + 32;
            let mut offsets = radix_offsets(&count);
            for packed in &from {
                let digit = ((packed >> shift) & 0xff) as usize;
                to[offsets[digit]] = *packed;
                offsets[digit] += 1;
            }
            std::mem::swap(&mut from, &mut to);
        }
        drop(to);
        // `u64` to `i64` keeps size and alignment, so this in-place collect reuses `from`'s
        // allocation: the output is the scratch buffer, with no further allocation.
        let order: Vec<i64> = from
            .into_iter()
            .map(|packed| (packed & 0xffff_ffff) as i64)
            .collect();
        return Ok(order);
    }
    let mut from: Vec<i64> = (0..len as i64).collect();
    charge(array_bytes(ElementType::I64, 1, len))?;
    let mut to = vec![0i64; len];
    for (shift, count) in passes {
        let mut offsets = radix_offsets(&count);
        for &position in &from {
            let digit = ((items[position as usize].radix_key() >> shift) & 0xff) as usize;
            to[offsets[digit]] = position;
            offsets[digit] += 1;
        }
        std::mem::swap(&mut from, &mut to);
    }
    Ok(from)
}

/// The comparison sort the radix sort replaces; kept as the reference its tests compare to.
#[cfg(test)]
fn comparison_order<T: Numeric>(items: &[T]) -> Vec<usize> {
    let mut indices: Vec<usize> = (0..items.len()).collect();
    indices.sort_by(|a, b| items[*a].partial_cmp(&items[*b]).expect("finite elements"));
    indices
}

fn order<T: Numeric>(
    function: ArrayFunction,
    args: &[Value],
    charge: &mut Charge<'_>,
    held: &mut usize,
) -> Result<Value, ArrayError> {
    use ArrayFunction::*;
    let array = array_arg(args, 0)?;
    let items = T::items(&array.data);
    let name = function.static_guest_name();
    if function == Cumsum {
        charge(array_bytes(T::TYPE, 1, items.len()))?;
        let mut out = Vec::with_capacity(items.len());
        let mut running = T::zero();
        for (index, item) in items.iter().enumerate() {
            running = running
                .add(*item)
                .map_err(|code| element_error(code, name, T::TYPE, index))?;
            out.push(running);
        }
        return finish(vec![items.len()], out);
    }
    if array.shape.len() != 1 {
        return error(
            "R_ARRAY_SHAPE",
            format!(
                "{name} needs a rank-1 array, got rank {}",
                array.shape.len()
            ),
        );
    }
    if items.len() >= RADIX_MIN_LEN {
        if function == Argsort {
            return finish(
                vec![items.len()],
                radix_argsort_stable(items, charge, held)?,
            );
        }
        let out = radix_sort_stable(items, charge, held)?;
        return finish(vec![items.len()], out);
    }
    hold(charge, held, items.len().saturating_mul(size_of::<usize>()))?;
    let mut indices: Vec<usize> = (0..items.len()).collect();
    // Elements are finite, so `partial_cmp` is total here; `sort_by` is stable.
    indices.sort_by(|a, b| items[*a].partial_cmp(&items[*b]).expect("finite elements"));
    if function == Argsort {
        charge(array_bytes(ElementType::I64, 1, items.len()))?;
        let out: Vec<i64> = indices.into_iter().map(|index| index as i64).collect();
        return finish(vec![items.len()], out);
    }
    charge(array_bytes(T::TYPE, 1, items.len()))?;
    let out: Vec<T> = indices.into_iter().map(|index| items[index]).collect();
    finish(vec![items.len()], out)
}

fn dot<T: Element>(args: &[Value]) -> Result<Value, ArrayError> {
    let (a, b) = (array_arg(args, 0)?, array_arg(args, 1)?);
    if a.shape.len() != 1 || a.shape != b.shape {
        return error(
            "R_ARRAY_SHAPE",
            format!(
                "array_dot needs two rank-1 arrays of equal length, got {:?} and {:?}",
                a.shape, b.shape
            ),
        );
    }
    let (x, y) = (T::items(&a.data), T::items(&b.data));
    if T::TYPE.is_integer() {
        let mut sum = ExactSum::default();
        for (p, q) in x.iter().zip(y) {
            let (p, q) = (p.to_int().expect("integer"), q.to_int().expect("integer"));
            match p.checked_mul(q) {
                Some(product) => sum.add(product),
                None => {
                    let product = &big_of(p) * &big_of(q);
                    let current = std::mem::take(&mut sum).value();
                    sum.big = Some(&current + &product);
                }
            }
        }
        return Ok(Value::Int(sum.value()));
    }
    float_value(
        x.iter()
            .zip(y)
            .fold(0.0, |total, (p, q)| total + p.to_f64() * q.to_f64()),
    )
}

/// Sums one block of the inner dimension into a row of the result, each step fused:
/// `cells[j] = scales[p] * right[p * m + j] + cells[j]` for `p` in order. On x86_64 with FMA the
/// whole loop is compiled with the instruction enabled, so it is vectorised (and a column, where
/// `m` is 1, is one `vfmadd` per step); otherwise `mul_add` is a library call. The results are
/// identical, every step being correctly rounded.
type FusedBlock = fn(&mut [f64], &[f64], &[f64]);

#[inline(always)]
fn fused_block_body(cells: &mut [f64], scales: &[f64], right: &[f64]) {
    let m = cells.len();
    for (p, scale) in scales.iter().enumerate() {
        for (cell, value) in cells.iter_mut().zip(&right[p * m..]) {
            *cell = scale.mul_add(*value, *cell);
        }
    }
}

fn fused_block_plain(cells: &mut [f64], scales: &[f64], right: &[f64]) {
    fused_block_body(cells, scales, right)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "fma")]
unsafe fn fused_block_fma_inner(cells: &mut [f64], scales: &[f64], right: &[f64]) {
    fused_block_body(cells, scales, right)
}

#[cfg(target_arch = "x86_64")]
fn fused_block_fma(cells: &mut [f64], scales: &[f64], right: &[f64]) {
    // SAFETY: only chosen by `fused_blocks` after `fma` was detected at run time.
    unsafe { fused_block_fma_inner(cells, scales, right) }
}

fn fused_blocks() -> FusedBlock {
    #[cfg(target_arch = "x86_64")]
    if is_x86_feature_detected!("fma") {
        return fused_block_fma;
    }
    fused_block_plain
}

fn matmul<T: Element>(
    args: &[Value],
    charge: &mut Charge<'_>,
    held: &mut usize,
) -> Result<Value, ArrayError> {
    let (a, b) = (array_arg(args, 0)?, array_arg(args, 1)?);
    let (n, k) = match a.shape.as_slice() {
        [n, k] => (*n, *k),
        _ => {
            return error(
                "R_ARRAY_SHAPE",
                format!(
                    "array_matmul needs a rank-2 left operand, got {:?}",
                    a.shape
                ),
            )
        }
    };
    let (kb, m, vector) = match b.shape.as_slice() {
        [kb, m] => (*kb, *m, false),
        [kb] => (*kb, 1, true),
        _ => {
            return error(
                "R_ARRAY_SHAPE",
                format!(
                    "array_matmul needs a rank-1 or rank-2 right operand, got {:?}",
                    b.shape
                ),
            )
        }
    };
    if k != kb {
        return error(
            "R_ARRAY_SHAPE",
            format!("cannot multiply {:?} by {:?}", a.shape, b.shape),
        );
    }
    let shape = if vector { vec![n] } else { vec![n, m] };
    charge(array_bytes(T::TYPE, shape.len(), n * m))?;
    let (x, y) = (T::items(&a.data), T::items(&b.data));
    if T::TYPE.is_integer() {
        hold(charge, held, (n * m).saturating_mul(size_of::<i128>()))?;
        let mut acc = vec![0i128; n * m];
        for i in 0..n {
            for p in 0..k {
                let left = x[i * k + p].to_int().expect("integer");
                if left == 0 {
                    continue;
                }
                let row = &mut acc[i * m..(i + 1) * m];
                for (j, cell) in row.iter_mut().enumerate() {
                    let overflow = || element_error(OVERFLOW, "array_matmul", T::TYPE, i * m + j);
                    let product = left
                        .checked_mul(y[p * m + j].to_int().expect("integer"))
                        .ok_or_else(overflow)?;
                    *cell = cell.checked_add(product).ok_or_else(overflow)?;
                }
            }
        }
        let mut out = Vec::with_capacity(n * m);
        for (index, value) in acc.into_iter().enumerate() {
            out.push(
                T::from_int(value)
                    .ok_or_else(|| element_error(OVERFLOW, "array_matmul", T::TYPE, index))?,
            );
        }
        return finish(shape, out);
    }
    // Float64 operands are borrowed as they are; other float types are widened once.
    let native = match (&a.data, &b.data) {
        (ArrayData::F64(x), ArrayData::F64(y)) => Some((x.as_slice(), y.as_slice())),
        _ => None,
    };
    // For Float64 the accumulator becomes the result's storage, which the output charge above
    // already covers; for other types it is a temporary, held along with the widened operands.
    let temporaries = if native.is_some() {
        0
    } else {
        x.len() + y.len() + n * m
    };
    hold(charge, held, temporaries.saturating_mul(size_of::<f64>()))?;
    let (left, right) = match native {
        Some(pair) => (Cow::Borrowed(pair.0), Cow::Borrowed(pair.1)),
        None => (
            Cow::Owned(x.iter().map(|item| item.to_f64()).collect::<Vec<f64>>()),
            Cow::Owned(y.iter().map(|item| item.to_f64()).collect::<Vec<f64>>()),
        ),
    };
    let mut acc = vec![0.0f64; n * m];
    if n == 1 || m == 1 {
        // A single row or column cannot fill a register tile, so it is summed here the way the
        // tile kernels sum every element: blocks of `KC` in the inner dimension in order, each
        // block fused from zero and then added to the result. A slice of a product therefore
        // equals the matching part of the whole product bit for bit.
        let mut block = if k > matmul::KC {
            hold(charge, held, m.saturating_mul(size_of::<f64>()))?;
            vec![0.0f64; m]
        } else {
            Vec::new()
        };
        let fused = fused_blocks();
        for i in 0..n {
            let row = &mut acc[i * m..(i + 1) * m];
            for (index, start) in (0..k).step_by(matmul::KC).enumerate() {
                let end = k.min(start + matmul::KC);
                // The first block can sum straight into the zeroed row. Adding it to zero changes
                // nothing but the sign of a zero (the tile kernels add every block to +0.0), so
                // that is normalised after it.
                let cells: &mut [f64] = if index == 0 { &mut *row } else { &mut block };
                if index > 0 {
                    cells.fill(0.0);
                }
                fused(
                    cells,
                    &left[i * k + start..i * k + end],
                    &right[start * m..],
                );
                if index > 0 {
                    for (cell, partial) in row.iter_mut().zip(&block) {
                        *cell += partial;
                    }
                } else {
                    for cell in row.iter_mut() {
                        *cell += 0.0;
                    }
                }
            }
        }
    } else {
        let dims = (n, k, m);
        let threads = matmul::threads_for(dims);
        hold(charge, held, matmul::scratch_bytes(dims, threads))?;
        matmul::matmul_f64(&left, &right, &mut acc, dims, threads, matmul::native_isa());
    }
    if T::TYPE == ElementType::F64 {
        // The accumulator is already the result's storage: check it and hand it over.
        if let Some(index) = acc.iter().position(|value| !value.is_finite()) {
            return Err(element_error(NONFINITE, "array_matmul", T::TYPE, index));
        }
        return Ok(Value::Array(Shared::new(ArrayValue::new(
            shape,
            ArrayData::F64(acc),
        )?)));
    }
    let mut out = Vec::with_capacity(n * m);
    for (index, value) in acc.into_iter().enumerate() {
        out.push(
            T::from_float(value)
                .ok_or_else(|| element_error(NONFINITE, "array_matmul", T::TYPE, index))?,
        );
    }
    finish(shape, out)
}

fn generate(
    function: ArrayFunction,
    args: &[Value],
    charge: &mut Charge<'_>,
) -> Result<Value, ArrayError> {
    use ArrayFunction::*;
    match function {
        Range => {
            let (start, stop, step) = (int_arg(args, 0)?, int_arg(args, 1)?, int_arg(args, 2)?);
            if step == 0 {
                return error("R_ARRAY_ARGUMENT", "array_i64_range step must not be 0");
            }
            let overflow = || {
                (
                    "R_ARRAY_CONVERSION",
                    "array_i64_range values must fit in i64".to_string(),
                )
            };
            // Operands are i128, so the span, the count and the last value are all checked.
            let span = stop.checked_sub(start).ok_or_else(overflow)?;
            let count_wide: u128 = if (span > 0) == (step > 0) && span != 0 {
                let (distance, stride) = (span.unsigned_abs(), step.unsigned_abs());
                distance / stride + u128::from(distance % stride != 0)
            } else {
                0
            };
            let count = usize::try_from(count_wide).map_err(|_| overflow())?;
            let last = match count_wide.checked_sub(1) {
                Some(steps) => i128::try_from(steps)
                    .ok()
                    .and_then(|steps| step.checked_mul(steps))
                    .and_then(|offset| start.checked_add(offset))
                    .ok_or_else(overflow)?,
                None => start,
            };
            if i64::try_from(start).is_err() || i64::try_from(last).is_err() {
                return Err(overflow());
            }
            charge(array_bytes(ElementType::I64, 1, count))?;
            let out: Vec<i64> = (0..count)
                .map(|index| (start + step * index as i128) as i64)
                .collect();
            finish(vec![count], out)
        }
        Linspace => {
            let (start, stop) = (float_arg(args, 0)?, float_arg(args, 1)?);
            let count = usize::try_from(int_arg(args, 2)?).map_err(|_| {
                (
                    "R_ARRAY_SHAPE",
                    "array_f64_linspace count must not be negative".to_string(),
                )
            })?;
            charge(array_bytes(ElementType::F64, 1, count))?;
            let step = if count > 1 {
                (stop - start) / (count - 1) as f64
            } else {
                0.0
            };
            let mut out: Vec<f64> = (0..count)
                .map(|index| start + step * index as f64)
                .collect();
            if count > 1 {
                out[count - 1] = stop;
            }
            if out.iter().any(|value| !value.is_finite()) {
                return error(NONFINITE, "array_f64_linspace produced a non-finite value");
            }
            finish(vec![count], out)
        }
        Random | Normal => {
            let seed = match &args[0] {
                Value::Int(seed) => crate::bigint_low_u64(seed),
                other => return error("R_TYPE_INVALID", format!("expected Int, found {other}")),
            };
            let shape = shape_from_list(&args[1])?;
            let size =
                shape_size(&shape).ok_or(("R_ARRAY_SHAPE", "shape is too large".to_string()))?;
            charge(array_bytes(ElementType::F64, shape.len(), size))?;
            let mut state = seed;
            let mut next = || {
                state = state.wrapping_add(crate::SPLITMIX64_GAMMA);
                crate::random_unit_float(state).get()
            };
            let out: Vec<f64> = if function == Random {
                (0..size).map(|_| next()).collect()
            } else {
                let mut out = Vec::with_capacity(size);
                while out.len() < size {
                    // 1 - u lies in (0, 1], so the logarithm is finite.
                    let radius = (-2.0 * (1.0 - next()).ln()).sqrt();
                    let angle = std::f64::consts::TAU * next();
                    out.push(radius * angle.cos());
                    if out.len() < size {
                        out.push(radius * angle.sin());
                    }
                }
                out
            };
            finish(shape, out)
        }
        _ => unreachable!("generator dispatch"),
    }
}

fn shape_from_list(value: &Value) -> Result<Vec<usize>, ArrayError> {
    let len = value
        .list_len()
        .ok_or(("R_TYPE_INVALID", "expected a List of extents".to_string()))?;
    (0..len)
        .map(|index| match value.list_item(index) {
            Some(Value::Int(extent)) => extent.to_usize().ok_or_else(|| {
                (
                    "R_ARRAY_SHAPE",
                    format!("extent {extent} must be a non-negative integer"),
                )
            }),
            _ => error("R_TYPE_INVALID", "expected Int extents"),
        })
        .collect()
}

macro_rules! with_numeric {
    ($element:expr, $T:ident => $body:expr) => {
        match $element {
            ElementType::I8 => {
                type $T = i8;
                $body
            }
            ElementType::I16 => {
                type $T = i16;
                $body
            }
            ElementType::I32 => {
                type $T = i32;
                $body
            }
            ElementType::I64 => {
                type $T = i64;
                $body
            }
            ElementType::U8 => {
                type $T = u8;
                $body
            }
            ElementType::U16 => {
                type $T = u16;
                $body
            }
            ElementType::U32 => {
                type $T = u32;
                $body
            }
            ElementType::U64 => {
                type $T = u64;
                $body
            }
            ElementType::F32 => {
                type $T = f32;
                $body
            }
            ElementType::F64 => {
                type $T = f64;
                $body
            }
            ElementType::Bool => {
                return error(
                    "R_TYPE_INVALID",
                    "this array function needs a numeric array",
                )
            }
        }
    };
}

/// Charges a transient buffer and notes it in `held`, so `apply` can release it however the
/// kernel ends.
pub(crate) fn hold(
    charge: &mut Charge<'_>,
    held: &mut usize,
    bytes: usize,
) -> Result<(), ArrayError> {
    charge(bytes)?;
    *held = held.saturating_add(bytes);
    Ok(())
}

pub fn apply(
    function: ArrayFunction,
    element: ElementType,
    args: &mut [Value],
    charge: &mut Charge<'_>,
    release: &mut Release<'_>,
) -> Result<Value, ArrayError> {
    let mut held = 0usize;
    let result = apply_kernel(function, element, args, charge, &mut held);
    release(held);
    result
}

fn apply_kernel(
    function: ArrayFunction,
    element: ElementType,
    args: &mut [Value],
    charge: &mut Charge<'_>,
    held: &mut usize,
) -> Result<Value, ArrayError> {
    use ArrayFunction::*;
    if !function.element_class().accepts(element) {
        return error(
            "R_TYPE_INVALID",
            format!(
                "{} does not accept {} arrays",
                function.guest_name_for(element),
                element.name()
            ),
        );
    }
    match function {
        Add | Sub | Mul | Div | Minimum | Maximum | AddScalar | SubScalar | MulScalar
        | DivScalar => with_numeric!(element, T => arithmetic::<T>(function, args, charge)),
        Neg => with_numeric!(element, T => map_owned(args, charge, "array_neg", |x: T| {
            Numeric::neg(x).map_err(|code| (code, String::new()))
        })),
        Abs => with_numeric!(element, T => map_owned(args, charge, "array_abs", |x: T| {
            Numeric::abs(x).map_err(|code| (code, String::new()))
        })),
        Clip => with_numeric!(element, T => {
            let (low, high) = (T::from_value(&args[1])?, T::from_value(&args[2])?);
            if low > high {
                return error("R_ARRAY_ARGUMENT", "array_clip needs low <= high");
            }
            map_owned(args, charge, "array_clip", |x: T| {
                Ok(if x < low { low } else if x > high { high } else { x })
            })
        }),
        Sqrt | Exp | Log | Log10 | Log2 | Sin | Cos | Tan | Asin | Acos | Atan | Sinh | Cosh
        | Tanh | Floor | Ceil | Round | Pow => match element {
            ElementType::F32 => float_math::<f32>(function, args, charge),
            _ => float_math::<f64>(function, args, charge),
        },
        Eq | Ne | Lt | Le | Gt | Ge | EqScalar | NeScalar | LtScalar | LeScalar | GtScalar
        | GeScalar => with_element!(element, T => compare::<T>(function, args, charge)),
        And | Or | Not | Any | All | Count => logic(function, args, charge),
        Where | Filter => with_element!(element, T => select::<T>(function, args, charge)),
        Sum | Prod | Min | Max | Argmin | Argmax | Mean | Var | Std => {
            with_numeric!(element, T => reduce::<T>(function, args))
        }
        SumAxis | MinAxis | MaxAxis | MeanAxis => {
            with_numeric!(element, T => reduce_axis::<T>(function, args, charge))
        }
        Sort | Argsort | Cumsum => {
            with_numeric!(element, T => order::<T>(function, args, charge, held))
        }
        Dot => with_numeric!(element, T => dot::<T>(args)),
        Matmul => with_numeric!(element, T => matmul::<T>(args, charge, held)),
        Range | Linspace | Random | Normal => generate(function, args, charge),
        Take => with_element!(element, T => take::<T>(args, charge)),
        Factorize => with_element!(element, T => factorize::<T>(args, charge, held)),
        FirstIndex | CountBy => by_code(function, args, charge),
        SumBy | MinBy | MaxBy | MeanBy => {
            with_numeric!(element, T => reduce_by::<T>(function, args, charge))
        }
        JoinIndex => join_index(args, charge, held),
        RollingMin | RollingMax | RollingQuantile => rolling(function, args, charge),
        RollingMoments => rolling_moments(args, charge),
        Ewm => ewm(args, charge),
        Calendar => calendar(args, charge),
        Select => select_ranks(args, charge, held),
        FfillIndex | BfillIndex => crate::array_frames::fill_index(function, args, charge),
        Rank => crate::array_frames::rank(args, charge, held),
        Cummax | Cummin | Cumprod => {
            with_numeric!(element, T => crate::array_frames::cumulative::<T>(function, args, charge))
        }
        GroupMedian => crate::array_frames::group_median(args, charge, held),
        GroupNunique => {
            with_numeric!(element, T => crate::array_frames::group_nunique::<T>(args, charge, held))
        }
        HashMix => crate::array_frames::hash_mix(args, charge),
        MergeIndex => {
            with_numeric!(element, T => crate::array_frames::merge_index::<T>(args, charge, held))
        }
        _ => error(
            "R_TYPE_INVALID",
            format!(
                "{} is not a compute instruction",
                function.guest_name_for(element)
            ),
        ),
    }
}

/// A multiply-rotate hasher for integer keys; the grouping kernels hash millions of codes and
/// the default SipHash would dominate their cost. Keys are guest data, but the tables are
/// per-call and bounded by the allocation budget, so collision flooding only slows one call.
#[derive(Default)]
pub(crate) struct KeyHasher(u64);

impl std::hash::Hasher for KeyHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.write_u64(u64::from(*byte));
        }
    }
    fn write_u64(&mut self, value: u64) {
        self.0 = (self.0.rotate_left(5) ^ value).wrapping_mul(0x51_7c_c1_b7_27_22_0a_95);
    }
    fn write_i64(&mut self, value: i64) {
        self.write_u64(value as u64);
    }
    fn write_u128(&mut self, value: u128) {
        self.write_u64(value as u64);
        self.write_u64((value >> 64) as u64);
    }
    fn write_i128(&mut self, value: i128) {
        self.write_u128(value as u128);
    }
}

pub(crate) type KeyMap<K, V> =
    std::collections::HashMap<K, V, std::hash::BuildHasherDefault<KeyHasher>>;

pub(crate) fn rank1<'a>(array: &'a ArrayValue, name: &str) -> Result<&'a ArrayValue, ArrayError> {
    if array.shape.len() != 1 {
        return error(
            "R_ARRAY_SHAPE",
            format!(
                "{name} needs a rank-1 array, got rank {}",
                array.shape.len()
            ),
        );
    }
    Ok(array)
}

pub(crate) fn i64_items<'a>(array: &'a ArrayValue, name: &str) -> Result<&'a [i64], ArrayError> {
    let array = rank1(array, name)?;
    match &array.data {
        guion_model::ArrayData::I64(items) => Ok(items),
        _ => error("R_TYPE_INVALID", format!("{name} needs an Array[i64]")),
    }
}

pub(crate) fn group_count(args: &[Value], index: usize, name: &str) -> Result<usize, ArrayError> {
    let groups = int_arg(args, index)?;
    if groups < 0 || groups > i128::from(u32::MAX) {
        return error(
            "R_ARRAY_SHAPE",
            format!(
                "{name} needs a group count from 0 to {}, got {groups}",
                u32::MAX
            ),
        );
    }
    Ok(groups as usize)
}

/// Checks every code is a group index and returns them as positions.
pub(crate) fn group_codes(codes: &[i64], groups: usize, name: &str) -> Result<(), ArrayError> {
    for (row, code) in codes.iter().enumerate() {
        if *code < 0 || *code as u64 >= groups as u64 {
            return error(
                "R_ARRAY_INDEX",
                format!("{name}: code {code} at row {row} is outside 0..{groups}"),
            );
        }
    }
    Ok(())
}

fn take<T: Element>(args: &[Value], charge: &mut Charge<'_>) -> Result<Value, ArrayError> {
    let source = rank1(array_arg(args, 0)?, "array_take")?;
    let indices = i64_items(array_arg(args, 1)?, "array_take")?;
    let items = T::items(&source.data);
    charge(array_bytes(T::TYPE, 1, indices.len()))?;
    // Large gathers fill disjoint chunks on several threads; the failure reported is the first
    // bad index, as in a single pass.
    let out = collect_chunks::<T, (usize, i64)>(
        indices.len(),
        threads_for_elements(indices.len()),
        |offset, chunk| {
            for (at, (slot, index)) in chunk.iter_mut().zip(&indices[offset..]).enumerate() {
                match usize::try_from(*index)
                    .ok()
                    .and_then(|index| items.get(index))
                {
                    Some(item) => {
                        slot.write(*item);
                    }
                    None => return Err((offset + at, *index)),
                }
            }
            Ok(())
        },
    )
    .map_err(|(position, index)| {
        (
            "R_ARRAY_INDEX",
            format!(
                "array_take: index {index} at position {position} is outside 0..{}",
                items.len()
            ),
        )
    })?;
    finish(vec![indices.len()], out)
}

/// The hash key of an element: floats by value with `-0.0` equal to `0.0`.
pub(crate) fn element_key<T: Element>(item: T) -> i128 {
    match item.to_int() {
        Some(int) => int,
        None => i128::from((item.to_f64() + 0.0).to_bits()),
    }
}

fn factorize<T: Element>(
    args: &[Value],
    charge: &mut Charge<'_>,
    held: &mut usize,
) -> Result<Value, ArrayError> {
    let source = rank1(array_arg(args, 0)?, "array_factorize")?;
    let items = T::items(&source.data);
    charge(array_bytes(ElementType::I64, 1, items.len()))?;
    let out = crate::array_frames::factorize_keys(items, charge, held)?;
    finish(vec![items.len()], out)
}

/// Folds each row into the slot of its group (`codes` in `0..state.len()`), on several threads
/// when the codes do not decrease: the rows are cut where the group changes, so a group's rows
/// are folded by one thread in order and the result is that of one pass, floats included. The
/// failure reported is the one at the lowest row.
fn fold_groups<S: Send, E: Send>(
    codes: &[i64],
    state: &mut [S],
    fold: impl Fn(&mut S, usize) -> Result<(), E> + Sync,
) -> Result<(), E> {
    let threads = crate::parallel::threads_for_elements(codes.len()).min(state.len());
    if threads <= 1 || !codes.is_sorted() {
        for (row, &code) in codes.iter().enumerate() {
            fold(&mut state[code as usize], row)?;
        }
        return Ok(());
    }
    let mut parts = Vec::with_capacity(threads * 4);
    let (mut row, mut group, mut rest) = (0usize, 0usize, state);
    let step = codes.len().div_ceil(threads * 4).max(1);
    while row < codes.len() {
        let mut end = (row + step).min(codes.len());
        while end < codes.len() && codes[end] == codes[end - 1] {
            end += 1;
        }
        let upto = codes
            .get(end)
            .map_or(group + rest.len(), |&code| code as usize);
        let (slots, after) = rest.split_at_mut(upto - group);
        parts.push(std::sync::Mutex::new(Some((row..end, group, slots))));
        (row, group, rest) = (end, upto, after);
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    let failed: std::sync::Mutex<Option<(usize, E)>> = std::sync::Mutex::new(None);
    crate::parallel::run_on_pool(threads, &|| loop {
        let at = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let Some(part) = parts.get(at) else { return };
        let taken = part.lock().unwrap_or_else(|held| held.into_inner()).take();
        let Some((rows, base, slots)) = taken else {
            return;
        };
        for row in rows {
            if let Err(error) = fold(&mut slots[codes[row] as usize - base], row) {
                let mut held = failed.lock().unwrap_or_else(|held| held.into_inner());
                if held.as_ref().is_none_or(|(known, _)| row < *known) {
                    *held = Some((row, error));
                }
                break;
            }
        }
    });
    match failed.into_inner().unwrap_or_else(|held| held.into_inner()) {
        Some((_, error)) => Err(error),
        None => Ok(()),
    }
}

fn by_code(
    function: ArrayFunction,
    args: &[Value],
    charge: &mut Charge<'_>,
) -> Result<Value, ArrayError> {
    let name = if function == ArrayFunction::FirstIndex {
        "array_first_index"
    } else {
        "array_count_by"
    };
    let codes = i64_items(array_arg(args, 0)?, name)?;
    let groups = group_count(args, 1, name)?;
    group_codes(codes, groups, name)?;
    charge(array_bytes(ElementType::I64, 1, groups))?;
    if function == ArrayFunction::FirstIndex {
        let mut out = vec![-1i64; groups];
        for (row, code) in codes.iter().enumerate().rev() {
            out[*code as usize] = row as i64;
        }
        return finish(vec![groups], out);
    }
    let mut out = vec![0i64; groups];
    let counted = fold_groups::<i64, std::convert::Infallible>(codes, &mut out, |count, _| {
        *count += 1;
        Ok(())
    });
    match counted {
        Ok(()) => {}
        Err(never) => match never {},
    }
    finish(vec![groups], out)
}

fn reduce_by<T: Numeric>(
    function: ArrayFunction,
    args: &[Value],
    charge: &mut Charge<'_>,
) -> Result<Value, ArrayError> {
    use ArrayFunction::*;
    let name = match function {
        SumBy => "array_sum_by",
        MinBy => "array_min_by",
        MaxBy => "array_max_by",
        _ => "array_mean_by",
    };
    let values = rank1(array_arg(args, 0)?, name)?;
    let codes = i64_items(array_arg(args, 1)?, name)?;
    let groups = group_count(args, 2, name)?;
    let items = T::items(&values.data);
    if items.len() != codes.len() {
        return error(
            "R_ARRAY_SHAPE",
            format!(
                "{name} needs one code per value, got {} values and {} codes",
                items.len(),
                codes.len()
            ),
        );
    }
    group_codes(codes, groups, name)?;
    let empty_group = |seen: &[bool]| -> Result<(), ArrayError> {
        match seen.iter().position(|seen| !seen) {
            Some(group) => error(
                "R_ARRAY_EMPTY",
                format!("{name}: group {group} has no values"),
            ),
            None => Ok(()),
        }
    };
    match function {
        SumBy => {
            charge(array_bytes(T::TYPE, 1, groups))?;
            let mut out = vec![T::zero(); groups];
            fold_groups(codes, &mut out, |slot: &mut T, row| {
                *slot = slot
                    .add(items[row])
                    .map_err(|code| element_error(code, name, T::TYPE, row))?;
                Ok::<(), ArrayError>(())
            })?;
            finish(vec![groups], out)
        }
        MinBy | MaxBy => {
            charge(array_bytes(T::TYPE, 1, groups).saturating_add(groups))?;
            let mut out = vec![T::zero(); groups];
            let mut seen = vec![false; groups];
            for (item, code) in items.iter().zip(codes) {
                let group = *code as usize;
                let better = !seen[group]
                    || if function == MinBy {
                        *item < out[group]
                    } else {
                        *item > out[group]
                    };
                if better {
                    out[group] = *item;
                    seen[group] = true;
                }
            }
            empty_group(&seen)?;
            finish(vec![groups], out)
        }
        _ => {
            charge(array_bytes(ElementType::F64, 1, groups).saturating_add(groups * 16))?;
            let mut totals = vec![(0.0f64, 0u64); groups];
            let summed = fold_groups::<_, std::convert::Infallible>(
                codes,
                &mut totals,
                |(sum, count), row| {
                    *sum += items[row].to_f64();
                    *count += 1;
                    Ok(())
                },
            );
            match summed {
                Ok(()) => {}
                Err(never) => match never {},
            }
            let seen: Vec<bool> = totals.iter().map(|(_, count)| *count > 0).collect();
            empty_group(&seen)?;
            let mut out = Vec::with_capacity(groups);
            for (group, (sum, count)) in totals.iter().enumerate() {
                let mean = sum / *count as f64;
                if !mean.is_finite() {
                    return error(NONFINITE, format!("{name} is not finite at group {group}"));
                }
                out.push(mean + 0.0);
            }
            finish(vec![groups], out)
        }
    }
}

fn f64_items<'a>(array: &'a ArrayValue, name: &str) -> Result<&'a [f64], ArrayError> {
    let array = rank1(array, name)?;
    match &array.data {
        guion_model::ArrayData::F64(items) => Ok(items),
        _ => error("R_TYPE_INVALID", format!("{name} needs an Array[f64]")),
    }
}

/// The value at quantile `q` of the sorted, non-empty `sorted`, as `quantile_sorted` in the frames
/// package computes it; `how` is 0 linear, 1 lower, 2 higher, 3 midpoint, 4 nearest.
fn quantile_of_sorted(sorted: &[f64], q: f64, how: i64) -> f64 {
    let last = sorted.len() - 1;
    let position = q * last as f64;
    let below = position as usize;
    let above = (below + 1).min(last);
    let fraction = position - below as f64;
    let low = sorted[below];
    let high = sorted[above];
    match how {
        1 => low,
        2 => {
            if fraction > 0.0 {
                high
            } else {
                low
            }
        }
        3 => {
            if fraction > 0.0 {
                (low + high) / 2.0
            } else {
                low
            }
        }
        4 => {
            if fraction > 0.5 || (fraction == 0.5 && above.is_multiple_of(2)) {
                high
            } else {
                low
            }
        }
        _ => {
            let gap = high - low;
            if fraction >= 0.5 {
                high - gap * (1.0 - fraction)
            } else {
                low + gap * fraction
            }
        }
    }
}

/// `array_rolling_min`, `array_rolling_max` and `array_rolling_quantile`: `(values, bounds, params)`
/// where `bounds` is the window starts, then the window ends, then 1 for each row that holds a
/// value and 0 for a missing one (`3 * n` entries), and `params` is `[min_periods]` for min and
/// max and `[min_periods, q, how]` for the quantile. The result has `2 * n` entries: the value of
/// each window (0 where there is none), then 1 for each window that has one and 0 for the others.
fn rolling(
    function: ArrayFunction,
    args: &[Value],
    charge: &mut Charge<'_>,
) -> Result<Value, ArrayError> {
    use std::collections::VecDeque;
    let name = function.static_guest_name();
    let values = f64_items(array_arg(args, 0)?, name)?;
    let bounds = i64_items(array_arg(args, 1)?, name)?;
    let params = f64_items(array_arg(args, 2)?, name)?;
    let n = values.len();
    if bounds.len() != n.saturating_mul(3) {
        return error(
            "R_ARRAY_SHAPE",
            format!(
                "{name} needs 3 bounds per value (starts, ends, present), got {} values and {} bounds",
                n,
                bounds.len()
            ),
        );
    }
    let quantile = function == ArrayFunction::RollingQuantile;
    if params.len() != if quantile { 3 } else { 1 } {
        return error(
            "R_ARRAY_SHAPE",
            format!(
                "{name} needs {} parameters, got {}",
                if quantile { "3" } else { "1" },
                params.len()
            ),
        );
    }
    charge(array_bytes(ElementType::F64, 1, n.saturating_mul(2)))?;
    charge(n.saturating_mul(16).saturating_add(64))?;
    let min_periods = params[0].max(0.0) as usize;
    let q = if quantile { params[1] } else { 0.0 };
    let how = if quantile { params[2] as i64 } else { 0 };
    let clamp = |value: i64| value.clamp(0, n as i64) as usize;
    let starts: Vec<usize> = bounds[..n].iter().map(|v| clamp(*v)).collect();
    let ends: Vec<usize> = bounds[n..2 * n]
        .iter()
        .zip(&starts)
        .map(|(e, s)| clamp(*e).max(*s))
        .collect();
    let present = &bounds[2 * n..];
    // Windows that only move forward can be slid; any other set is rebuilt row by row.
    let monotone = (1..n).all(|row| starts[row] >= starts[row - 1] && ends[row] >= ends[row - 1]);
    let mut counts = Vec::with_capacity(n + 1);
    counts.push(0usize);
    for flag in present {
        counts.push(counts.last().copied().unwrap_or(0) + usize::from(*flag != 0));
    }
    let mut out = vec![0.0f64; 2 * n];
    let is_min = function == ArrayFunction::RollingMin;
    if !quantile {
        let better = |new: f64, old: f64| if is_min { new <= old } else { new >= old };
        if monotone {
            // The queue at any row is what sliding from that row's window start alone would hold,
            // so chunks of rows slide on their own threads and give the values of one pass.
            let slide = |offset: usize, values_out: &mut [f64], found_out: &mut [f64]| {
                let mut deque: VecDeque<usize> = VecDeque::new();
                let mut high = starts.get(offset).copied().unwrap_or(0);
                for (at, (value, found)) in values_out.iter_mut().zip(found_out).enumerate() {
                    let row = offset + at;
                    while high < ends[row] {
                        if present[high] != 0 {
                            while let Some(back) = deque.back() {
                                if better(values[high], values[*back]) {
                                    deque.pop_back();
                                } else {
                                    break;
                                }
                            }
                            deque.push_back(high);
                        }
                        high += 1;
                    }
                    while let Some(front) = deque.front() {
                        if *front < starts[row] {
                            deque.pop_front();
                        } else {
                            break;
                        }
                    }
                    let seen = counts[ends[row]] - counts[starts[row]];
                    if seen > 0 && seen >= min_periods {
                        if let Some(front) = deque.front() {
                            *value = values[*front];
                            *found = 1.0;
                        }
                    }
                }
            };
            let threads = crate::parallel::threads_for_elements(n).min(16);
            let chunk = n.div_ceil(threads.max(1)).max(1);
            // Windows that are long beside a chunk would be read again by every thread.
            let short = (0..n)
                .step_by(chunk)
                .all(|row| ends[row] - starts[row] <= chunk / 4);
            let (values_out, found_out) = out.split_at_mut(n);
            if threads > 1 && short {
                let jobs: Vec<_> = values_out
                    .chunks_mut(chunk)
                    .zip(found_out.chunks_mut(chunk))
                    .enumerate()
                    .collect();
                let jobs = std::sync::Mutex::new(jobs.into_iter());
                crate::parallel::run_on_pool(threads, &|| loop {
                    let job = jobs
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .next();
                    let Some((index, (values_out, found_out))) = job else {
                        return;
                    };
                    slide(index * chunk, values_out, found_out);
                });
            } else {
                slide(0, values_out, found_out);
            }
        } else {
            for row in 0..n {
                let seen = counts[ends[row]] - counts[starts[row]];
                if seen == 0 || seen < min_periods {
                    continue;
                }
                let mut best: Option<f64> = None;
                for at in starts[row]..ends[row] {
                    if present[at] != 0 {
                        best = Some(match best {
                            Some(old) if !better(values[at], old) => old,
                            _ => values[at],
                        });
                    }
                }
                if let Some(value) = best {
                    out[row] = value;
                    out[n + row] = 1.0;
                }
            }
        }
    } else {
        let mut sorted: Vec<f64> = Vec::new();
        let mut low = 0usize;
        let mut high = 0usize;
        for row in 0..n {
            if monotone {
                while high < ends[row] {
                    if present[high] != 0 {
                        let value = values[high];
                        let at = sorted.partition_point(|item| item.total_cmp(&value).is_lt());
                        sorted.insert(at, value);
                    }
                    high += 1;
                }
                while low < starts[row] {
                    if present[low] != 0 {
                        let value = values[low];
                        let at = sorted.partition_point(|item| item.total_cmp(&value).is_lt());
                        sorted.remove(at);
                    }
                    low += 1;
                }
            } else {
                sorted.clear();
                for at in starts[row]..ends[row] {
                    if present[at] != 0 {
                        sorted.push(values[at]);
                    }
                }
                sorted.sort_by(|a, b| a.total_cmp(b));
            }
            let seen = counts[ends[row]] - counts[starts[row]];
            if seen > 0 && seen >= min_periods && !sorted.is_empty() {
                out[row] = quantile_of_sorted(&sorted, q, how);
                out[n + row] = 1.0;
            }
        }
    }
    finish(vec![2 * n], out)
}

/// `array_rolling_moments(values, bounds, params)`: the sum, mean, variance, standard deviation or
/// standard error of every window in one pass, the way the frames package's prefix-sum version
/// computed them (running sums centred on the mean of the present values, a window of one repeated
/// value has variance exactly 0). `bounds` is the starts, the ends and 1 for each row holding a
/// value; `params` is `[min_periods, mode, ddof]` with `mode` 0 sum, 1 mean, 2 var, 3 std, 4 sem.
/// The result has the values of the windows then 1 for each window that has one: a window has a
/// result when it holds `min_periods` values (and, for the mean, one value; for the spread, more
/// than `ddof` values).
fn rolling_moments(args: &[Value], charge: &mut Charge<'_>) -> Result<Value, ArrayError> {
    let name = "array_rolling_moments";
    let values = f64_items(array_arg(args, 0)?, name)?;
    let bounds = i64_items(array_arg(args, 1)?, name)?;
    let params = f64_items(array_arg(args, 2)?, name)?;
    let n = values.len();
    if bounds.len() != n.saturating_mul(3) {
        return error(
            "R_ARRAY_SHAPE",
            format!(
                "{name} needs 3 bounds per value (starts, ends, present), got {} values and {} bounds",
                n,
                bounds.len()
            ),
        );
    }
    if params.len() != 3 {
        return error(
            "R_ARRAY_SHAPE",
            format!("{name} needs 3 parameters, got {}", params.len()),
        );
    }
    charge(array_bytes(ElementType::F64, 1, n.saturating_mul(6)))?;
    charge(n.saturating_mul(72).saturating_add(64))?;
    let min_periods = params[0].max(0.0) as i64;
    let mode = params[1] as i64;
    let ddof = params[2];
    if !(0..=4).contains(&mode) {
        return error("R_ARRAY_SHAPE", format!("{name} has no mode {mode}"));
    }
    let clamp = |value: i64| value.clamp(0, n as i64) as usize;
    let present = &bounds[2 * n..];
    let mut sum = 0.0f64;
    let mut count = 0usize;
    for (value, flag) in values.iter().zip(present) {
        if *flag != 0 {
            sum += *value;
            count += 1;
        }
    }
    let centre = if count == 0 { 0.0 } else { sum / count as f64 };
    // Prefix sums of the centred values and their squares, of the present rows, and of the changes
    // of value between one present row and the next.
    let spread = mode >= 2;
    let mut p1 = Vec::with_capacity(n + 1);
    let mut p2 = Vec::with_capacity(if spread { n + 1 } else { 0 });
    let mut counts = Vec::with_capacity(n + 1);
    let mut breaks = Vec::with_capacity(if spread { n } else { 0 });
    p1.push(0.0f64);
    if spread {
        p2.push(0.0f64);
    }
    counts.push(0i64);
    let (mut run1, mut run2, mut seen, mut changes) = (0.0f64, 0.0f64, 0i64, 0i64);
    let mut previous: Option<f64> = None;
    for (value, flag) in values.iter().zip(present) {
        if *flag != 0 {
            let centred = *value - centre;
            run1 += centred;
            run2 += centred * centred;
            seen += 1;
            if let Some(before) = previous {
                if before != *value {
                    changes += 1;
                }
            }
            previous = Some(*value);
        }
        p1.push(run1);
        if spread {
            p2.push(run2);
            breaks.push(changes);
        }
        counts.push(seen);
    }
    // For each row, the first present row at or after it (n when none).
    let mut next_present = Vec::new();
    if spread {
        next_present = vec![n; n + 1];
        for row in (0..n).rev() {
            next_present[row] = if present[row] != 0 {
                row
            } else {
                next_present[row + 1]
            };
        }
    }
    let mut out = vec![0.0f64; 2 * n];
    for row in 0..n {
        let start = clamp(bounds[row]);
        let end = clamp(bounds[n + row]).max(start);
        let nobs = counts[end] - counts[start];
        let enough = nobs >= min_periods;
        let (value, has) = match mode {
            0 => (p1[end] - p1[start] + nobs as f64 * centre, enough),
            1 => (
                (p1[end] - p1[start] + nobs as f64 * centre) / (nobs.max(1) as f64),
                enough && nobs > 0,
            ),
            _ => {
                let n_f = nobs.max(1) as f64;
                let s1 = p1[end] - p1[start];
                let s2 = p2[end] - p2[start];
                let mut squares = s2 - s1 * s1 / n_f;
                let first = next_present[start];
                let flat = first < end && breaks[end - 1] - breaks[first] == 0;
                if flat || squares < 0.0 {
                    squares = 0.0;
                }
                let usable = nobs as f64 - ddof > 0.0;
                let divisor = if usable { n_f - ddof } else { 1.0 };
                let mut var = squares / divisor;
                if mode >= 3 {
                    var = var.sqrt();
                }
                if mode == 4 {
                    var /= n_f.sqrt();
                }
                (var, enough && usable)
            }
        };
        if has {
            out[row] = value;
            out[n + row] = 1.0;
        }
    }
    finish(vec![2 * n], out)
}

/// `array_ewm(values, aux, params)`: the exponentially weighted mean, sum, variance or standard
/// deviation of a column in one pass, with the recurrences of pandas' `ewm`. `aux` is 1 for each
/// row that holds a value (n items), then the decay exponent from each row to the next (n items,
/// read only with times); `params` is `[alpha, adjust, ignore_na, min_periods, mode, bias,
/// use_times]` with `mode` 0 mean, 1 sum, 2 var, 3 std. The result has the values then 1 for each
/// row that has one.
fn ewm(args: &[Value], charge: &mut Charge<'_>) -> Result<Value, ArrayError> {
    let name = "array_ewm";
    let values = f64_items(array_arg(args, 0)?, name)?;
    let aux = f64_items(array_arg(args, 1)?, name)?;
    let params = f64_items(array_arg(args, 2)?, name)?;
    let n = values.len();
    if aux.len() != n.saturating_mul(2) {
        return error(
            "R_ARRAY_SHAPE",
            format!(
                "{name} needs 2 aux values per value (present, step), got {} values and {} aux",
                n,
                aux.len()
            ),
        );
    }
    if params.len() != 7 {
        return error(
            "R_ARRAY_SHAPE",
            format!("{name} needs 7 parameters, got {}", params.len()),
        );
    }
    charge(array_bytes(ElementType::F64, 1, n.saturating_mul(2)))?;
    charge(64)?;
    let alpha = params[0];
    let adjust = params[1] != 0.0;
    let ignore_na = params[2] != 0.0;
    let min_periods = params[3].max(0.0) as i64;
    let mode = params[4] as i64;
    let bias = params[5] != 0.0;
    let use_times = params[6] != 0.0;
    if !(0..=3).contains(&mode) {
        return error("R_ARRAY_SHAPE", format!("{name} has no mode {mode}"));
    }
    let (ok, steps) = aux.split_at(n);
    let old_factor = 1.0 - alpha;
    let new_wt = if adjust { 1.0 } else { alpha };
    let decay = |row: usize| {
        if use_times {
            old_factor.powf(steps[row])
        } else {
            old_factor
        }
    };
    let mut out = vec![0.0f64; 2 * n];
    let mut nobs = 0i64;
    let mut have = false;
    if mode <= 1 {
        let normalize = mode == 0;
        let mut weighted = 0.0f64;
        let mut old_wt = 1.0f64;
        for row in 0..n {
            let seen = ok[row] != 0.0;
            let current = values[row];
            if seen {
                nobs += 1;
            }
            if have {
                if seen || !ignore_na {
                    let factor = decay(row - 1);
                    if normalize {
                        old_wt *= factor;
                    } else {
                        weighted *= factor;
                    }
                    if seen {
                        if normalize {
                            let step_wt = if use_times && !adjust {
                                1.0 - old_wt
                            } else {
                                new_wt
                            };
                            if weighted != current {
                                weighted =
                                    (old_wt * weighted + step_wt * current) / (old_wt + step_wt);
                            }
                            old_wt = if adjust { old_wt + new_wt } else { 1.0 };
                        } else {
                            weighted += current;
                        }
                    }
                }
            } else if seen {
                weighted = current;
                have = true;
            }
            out[row] = weighted;
            if have && nobs >= min_periods {
                out[n + row] = 1.0;
            }
        }
    } else {
        let mut mean = 0.0f64;
        let mut cov = 0.0f64;
        let mut sum_wt = 1.0f64;
        let mut sum_wt2 = 1.0f64;
        let mut old_wt = 1.0f64;
        for row in 0..n {
            let seen = ok[row] != 0.0;
            let current = values[row];
            if seen {
                nobs += 1;
            }
            if row == 0 {
                if seen {
                    mean = current;
                    have = true;
                }
            } else if have {
                if seen || !ignore_na {
                    sum_wt *= old_factor;
                    sum_wt2 *= old_factor * old_factor;
                    old_wt *= old_factor;
                    if seen {
                        let old_mean = mean;
                        if mean != current {
                            mean = (old_wt * old_mean + new_wt * current) / (old_wt + new_wt);
                        }
                        cov = (old_wt * (cov + (old_mean - mean) * (old_mean - mean))
                            + new_wt * ((current - mean) * (current - mean)))
                            / (old_wt + new_wt);
                        sum_wt += new_wt;
                        sum_wt2 += new_wt * new_wt;
                        old_wt += new_wt;
                        if !adjust {
                            sum_wt /= old_wt;
                            sum_wt2 /= old_wt * old_wt;
                            old_wt = 1.0;
                        }
                    }
                }
            } else if seen {
                mean = current;
                have = true;
            }
            if have && nobs >= min_periods {
                let mut shown = None;
                if bias {
                    shown = Some(cov);
                } else {
                    let numerator = sum_wt * sum_wt;
                    let denominator = numerator - sum_wt2;
                    if denominator > 0.0 {
                        shown = Some(numerator / denominator * cov);
                    }
                }
                if let Some(value) = shown {
                    out[row] = if mode == 3 { value.sqrt() } else { value };
                    out[n + row] = 1.0;
                }
            }
        }
    }
    finish(vec![2 * n], out)
}

/// `array_calendar(micros, part)`: one calendar part of every instant (microseconds since
/// 1970-01-01 on whatever clock the caller chose) in the proleptic Gregorian calendar: `part` 0
/// year, 1 month, 2 day, 3 hour, 4 minute, 5 second (whole), 6 weekday (Monday is 0).
fn calendar(args: &[Value], charge: &mut Charge<'_>) -> Result<Value, ArrayError> {
    let name = "array_calendar";
    let micros = i64_items(array_arg(args, 0)?, name)?;
    let part = int_arg(args, 1)?;
    if !(0..=6).contains(&part) {
        return error(
            "R_ARRAY_SHAPE",
            format!("{name} needs a part from 0 (year) to 6 (weekday), got {part}"),
        );
    }
    let part = part as i64;
    charge(array_bytes(ElementType::I64, 1, micros.len()))?;
    const DAY: i64 = 86_400_000_000;
    let civil = |days: i64| -> i64 {
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        match part {
            0 => {
                let month = if mp < 10 { mp + 3 } else { mp - 9 };
                yoe + era * 400 + i64::from(month <= 2)
            }
            1 => {
                if mp < 10 {
                    mp + 3
                } else {
                    mp - 9
                }
            }
            _ => doy - (153 * mp + 2) / 5 + 1,
        }
    };
    let out: Vec<i64> = match part {
        0..=2 => {
            // Rows are usually in time order, so a run of rows on one day reuses the day's answer.
            let mut last_days = i64::MIN;
            let mut last_value = 0i64;
            micros
                .iter()
                .map(|value| {
                    let days = value.div_euclid(DAY);
                    if days != last_days {
                        last_days = days;
                        last_value = civil(days);
                    }
                    last_value
                })
                .collect()
        }
        3 => micros
            .iter()
            .map(|v| v.rem_euclid(DAY) / 3_600_000_000)
            .collect(),
        4 => micros
            .iter()
            .map(|v| v.rem_euclid(DAY) / 60_000_000 % 60)
            .collect(),
        5 => micros
            .iter()
            .map(|v| v.rem_euclid(DAY) / 1_000_000 % 60)
            .collect(),
        _ => micros
            .iter()
            .map(|v| (v.div_euclid(DAY) + 3).rem_euclid(7))
            .collect(),
    };
    finish(vec![out.len()], out)
}

/// `array_select(values, ranks)`: the values that would stand at each 0-based rank if `values`
/// were sorted ascending, without sorting all of them (one selection per distinct rank).
fn select_ranks(
    args: &[Value],
    charge: &mut Charge<'_>,
    held: &mut usize,
) -> Result<Value, ArrayError> {
    let name = "array_select";
    let values = f64_items(array_arg(args, 0)?, name)?;
    let ranks = i64_items(array_arg(args, 1)?, name)?;
    if let Some(bad) = ranks
        .iter()
        .find(|r| **r < 0 || **r as usize >= values.len())
    {
        return error(
            "R_ARRAY_INDEX",
            format!("{name}: rank {bad} is outside 0..{}", values.len()),
        );
    }
    hold(charge, held, array_bytes(ElementType::F64, 1, values.len()))?;
    charge(array_bytes(ElementType::F64, 1, ranks.len()))?;
    let mut buffer = values.to_vec();
    let mut wanted: Vec<usize> = ranks.iter().map(|r| *r as usize).collect();
    wanted.sort_unstable();
    wanted.dedup();
    fn go(buffer: &mut [f64], base: usize, wanted: &[usize]) {
        if wanted.is_empty() || buffer.is_empty() {
            return;
        }
        let middle = wanted.len() / 2;
        let rank = wanted[middle];
        buffer.select_nth_unstable_by(rank - base, |a, b| a.total_cmp(b));
        let (left, rest) = buffer.split_at_mut(rank - base);
        go(left, base, &wanted[..middle]);
        go(&mut rest[1..], rank + 1, &wanted[middle + 1..]);
    }
    go(&mut buffer, 0, &wanted);
    let out: Vec<f64> = ranks.iter().map(|r| buffer[*r as usize]).collect();
    finish(vec![out.len()], out)
}

fn join_index(
    args: &[Value],
    charge: &mut Charge<'_>,
    held: &mut usize,
) -> Result<Value, ArrayError> {
    let name = "array_join_index";
    let left = i64_items(array_arg(args, 0)?, name)?;
    let right = i64_items(array_arg(args, 1)?, name)?;
    let keep_unmatched = matches!(args[2], Value::Bool(true));
    // Right rows grouped by code, in right order: `slots[code]` indexes `starts`.
    // Per right row: its slot (8), a count (8), its table entry (about 24), its place in the
    // grouped rows (8), the group's start (8) and a fill cursor (8).
    hold(charge, held, right.len().saturating_mul(64))?;
    let mut slots: KeyMap<i64, usize> = KeyMap::default();
    let mut counts: Vec<usize> = Vec::new();
    let mut slot_of_row = Vec::with_capacity(right.len());
    for code in right {
        if *code < 0 {
            slot_of_row.push(usize::MAX);
            continue;
        }
        let next = counts.len();
        let slot = *slots.entry(*code).or_insert(next);
        if slot == next {
            counts.push(0);
        }
        counts[slot] += 1;
        slot_of_row.push(slot);
    }
    let mut starts = Vec::with_capacity(counts.len() + 1);
    let mut total = 0usize;
    for count in &counts {
        starts.push(total);
        total += count;
    }
    starts.push(total);
    let mut fill = starts.clone();
    let mut rows = vec![0usize; total];
    for (row, slot) in slot_of_row.iter().enumerate() {
        if *slot != usize::MAX {
            rows[fill[*slot]] = row;
            fill[*slot] += 1;
        }
    }
    let matches_of = |code: i64| -> Option<usize> {
        if code < 0 {
            None
        } else {
            slots.get(&code).copied()
        }
    };
    let mut pairs = 0usize;
    for code in left {
        let found = matches_of(*code).map_or(0, |slot| starts[slot + 1] - starts[slot]);
        let found = if found == 0 && keep_unmatched {
            1
        } else {
            found
        };
        pairs = pairs.checked_add(found).ok_or_else(|| {
            (
                "R_ARRAY_SHAPE",
                format!("{name}: the join has too many rows"),
            )
        })?;
    }
    let length = pairs.checked_mul(2).ok_or_else(|| {
        (
            "R_ARRAY_SHAPE",
            format!("{name}: the join has too many rows"),
        )
    })?;
    charge(array_bytes(ElementType::I64, 1, length))?;
    let mut out = vec![0i64; length];
    let mut next = 0usize;
    for (row, code) in left.iter().enumerate() {
        match matches_of(*code) {
            Some(slot) => {
                for right_row in &rows[starts[slot]..starts[slot + 1]] {
                    out[next] = row as i64;
                    out[pairs + next] = *right_row as i64;
                    next += 1;
                }
            }
            None if keep_unmatched => {
                out[next] = row as i64;
                out[pairs + next] = -1;
                next += 1;
            }
            None => {}
        }
    }
    finish(vec![length], out)
}

#[cfg(test)]
mod budget_tests {
    use super::*;
    use std::cell::Cell;

    fn array(element: ElementType, shape: Vec<usize>, fill: impl Fn(usize) -> i64) -> Value {
        let size: usize = shape.iter().product();
        let data = match element {
            ElementType::F64 => crate::array::Element::wrap(
                (0..size)
                    .map(|index| fill(index) as f64)
                    .collect::<Vec<f64>>(),
            ),
            ElementType::F32 => crate::array::Element::wrap(
                (0..size)
                    .map(|index| fill(index) as f32)
                    .collect::<Vec<f32>>(),
            ),
            _ => crate::array::Element::wrap((0..size).map(&fill).collect::<Vec<i64>>()),
        };
        Value::Array(Shared::new(ArrayValue::new(shape, data).expect("array")))
    }

    /// Runs a kernel against a simulated in-use budget of `limit` bytes. Returns the result
    /// and the bytes still charged afterwards.
    fn run(
        function: ArrayFunction,
        element: ElementType,
        mut args: Vec<Value>,
        limit: usize,
        used: &Cell<usize>,
    ) -> Result<Value, ArrayError> {
        let mut charge = |bytes: usize| {
            if used.get().saturating_add(bytes) > limit {
                Err(("R_ALLOCATION_LIMIT", "limit".to_string()))
            } else {
                used.set(used.get() + bytes);
                Ok(())
            }
        };
        let mut release = |bytes: usize| used.set(used.get() - bytes);
        crate::array::apply(function, element, &mut args, &mut charge, &mut release)
    }

    fn assert_limit(result: Result<Value, ArrayError>, what: &str) {
        match result {
            Err((code, _)) => assert_eq!(code, "R_ALLOCATION_LIMIT", "{what}"),
            Ok(_) => panic!("{what}: fit in a budget that holds only its output"),
        }
    }

    #[test]
    fn matmul_temporaries_do_not_fit_a_budget_that_holds_only_the_output() {
        for element in [ElementType::F64, ElementType::I64] {
            let a = array(element, vec![16, 16], |i| i as i64 % 7);
            let b = array(element, vec![16, 16], |i| i as i64 % 5);
            let output = array_bytes(element, 2, 256);
            let used = Cell::new(0);
            let result = run(ArrayFunction::Matmul, element, vec![a, b], output, &used);
            assert_limit(result, "matmul");
            assert_eq!(
                used.get(),
                output,
                "a failed matmul leaves only its output charge"
            );
        }
    }

    #[test]
    fn matmul_packing_buffers_are_charged_and_released() {
        let (a, b) = (
            array(ElementType::F64, vec![16, 16], |i| i as i64 % 7),
            array(ElementType::F64, vec![16, 16], |i| i as i64 % 5),
        );
        let output = array_bytes(ElementType::F64, 2, 256);
        // Float64 operands are borrowed and the accumulator is the output: only the packed panels
        // are held on top of the output.
        let dims = (16, 16, 16);
        let scratch = matmul::scratch_bytes(dims, matmul::threads_for(dims));
        assert!(scratch > 0);
        let copies = output + scratch - 1;
        let used = Cell::new(0);
        let result = run(
            ArrayFunction::Matmul,
            ElementType::F64,
            vec![a.clone(), b.clone()],
            copies,
            &used,
        );
        assert_limit(result, "matmul packing buffers");
        assert_eq!(used.get(), output, "a failed matmul leaves only its output");
        let used = Cell::new(0);
        let result = run(
            ArrayFunction::Matmul,
            ElementType::F64,
            vec![a, b],
            1 << 30,
            &used,
        );
        assert!(result.is_ok());
        assert_eq!(used.get(), output, "packing buffers are released");
    }

    #[test]
    fn a_single_row_keeps_the_sign_of_a_zero_the_tile_kernels_give() {
        // -1e-200 * 1e-200 underflows to -0.0; the tile kernels add every block to +0.0.
        let (rows, columns) = (8usize, 8usize);
        let left = array(ElementType::F64, vec![rows, 2], |_| 0);
        let right = array(ElementType::F64, vec![2, columns], |_| 0);
        let fill = |value: &Value, number: f64| {
            let Value::Array(source) = value else {
                unreachable!()
            };
            Value::Array(Shared::new(
                ArrayValue::new(
                    source.shape.clone(),
                    ArrayData::F64(vec![number; source.shape.iter().product()]),
                )
                .unwrap(),
            ))
        };
        let (a, b) = (fill(&left, -1e-200), fill(&right, 1e-200));
        let product = |a: Value, b: Value| {
            let used = Cell::new(0usize);
            match run(
                ArrayFunction::Matmul,
                ElementType::F64,
                vec![a, b],
                1 << 30,
                &used,
            ) {
                Ok(Value::Array(product)) => match &product.data {
                    ArrayData::F64(items) => items.clone(),
                    _ => panic!("not f64"),
                },
                other => panic!("matmul failed: {other:?}"),
            }
        };
        let whole = product(a, b.clone());
        let one_row = Value::Array(Shared::new(
            ArrayValue::new(vec![1, 2], ArrayData::F64(vec![-1e-200; 2])).unwrap(),
        ));
        let single = product(one_row, b);
        for (slice, tile) in single.iter().zip(&whole) {
            assert_eq!(slice.to_bits(), tile.to_bits());
        }
        assert_eq!(whole[0].to_bits(), 0.0f64.to_bits());
    }

    #[test]
    fn matmul_widening_copies_of_float32_operands_are_charged() {
        let (a, b) = (
            array(ElementType::F32, vec![16, 16], |i| i as i64 % 7),
            array(ElementType::F32, vec![16, 16], |i| i as i64 % 5),
        );
        let output = array_bytes(ElementType::F32, 2, 256);
        // Float32 operands are widened to f64 copies, so the same limit as the Float64 case
        // (output plus accumulator) is no longer enough.
        let used = Cell::new(0);
        let result = run(
            ArrayFunction::Matmul,
            ElementType::F32,
            vec![a, b],
            output + 256 * 8,
            &used,
        );
        assert_limit(result, "matmul widened copies");
        assert_eq!(used.get(), output);
    }

    #[test]
    fn sort_and_argsort_index_vectors_are_charged() {
        for (function, out_element) in [
            (ArrayFunction::Sort, ElementType::I64),
            (ArrayFunction::Argsort, ElementType::I64),
        ] {
            let a = array(ElementType::I64, vec![512], |i| (i as i64 * 7919) % 513);
            let output = array_bytes(out_element, 1, 512);
            let used = Cell::new(0);
            let result = run(function, ElementType::I64, vec![a], output, &used);
            assert_limit(result, "sort index vector");
        }
    }

    /// The radix path (at least 1,024 elements) under a tight limit: a budget that holds only
    /// the output fails, nothing stays charged after the failure, and a budget of exactly
    /// scratch plus output succeeds and leaves only the output.
    #[test]
    fn the_radix_sort_obeys_the_limit_and_releases_its_scratch() {
        let n = 2048;
        for function in [ArrayFunction::Sort, ArrayFunction::Argsort] {
            for element in [ElementType::F64, ElementType::I64, ElementType::F32] {
                let make = || array(element, vec![n], |i| (i as i64 * 7919) % 513 - 256);
                let out_element = if function == ArrayFunction::Sort {
                    element
                } else {
                    ElementType::I64
                };
                let output = array_bytes(out_element, 1, n);
                let scratch = if function == ArrayFunction::Sort {
                    array_bytes(element, 1, n)
                } else {
                    array_bytes(ElementType::I64, 1, n)
                };
                let used = Cell::new(0);
                let result = run(function, element, vec![make()], output, &used);
                assert_limit(result, "radix scratch");
                assert_eq!(used.get(), 0, "nothing stays charged after a failure");
                let histograms = element.width() * 2048;
                let used = Cell::new(0);
                let result = run(function, element, vec![make()], histograms - 1, &used);
                assert_limit(result, "radix histograms, one byte short");
                assert_eq!(used.get(), 0, "nothing stays charged after a failure");
                let used = Cell::new(0);
                let result = run(
                    function,
                    element,
                    vec![make()],
                    output + scratch + histograms - 1,
                    &used,
                );
                assert_limit(
                    result,
                    "radix histograms, scratch and output, one byte short",
                );
                assert_eq!(used.get(), 0, "nothing stays charged after a failure");
                let used = Cell::new(0);
                let result = run(
                    function,
                    element,
                    vec![make()],
                    output + scratch + histograms,
                    &used,
                );
                assert!(result.is_ok(), "{function:?} {element:?} fits exactly");
                assert_eq!(used.get(), output, "only the output stays charged");
            }
        }
    }

    #[test]
    fn factorize_hash_table_is_released() {
        let a = array(ElementType::I64, vec![256], |i| i as i64);
        let output = array_bytes(ElementType::I64, 1, 256);
        let used = Cell::new(0);
        let result = run(
            ArrayFunction::Factorize,
            ElementType::I64,
            vec![a],
            1 << 30,
            &used,
        );
        assert!(result.is_ok());
        assert_eq!(used.get(), output, "only the output stays charged");
    }

    /// A product with a single row or column is summed the way every element of a larger
    /// product is: in order of k, each step fused. So a slice of a product equals the matching
    /// part of the whole product to the last bit.
    #[test]
    fn a_single_row_or_column_matches_the_same_part_of_the_whole_product() {
        let value = |index: usize, salt: usize| {
            ((index * 7919 + salt * 104_729) % 100_003) as f64 / 99_991.0 - 0.37
        };
        let matrix = |rows: usize, columns: usize, salt: usize| {
            Value::Array(Shared::new(
                ArrayValue::new(
                    vec![rows, columns],
                    ArrayData::F64((0..rows * columns).map(|i| value(i, salt)).collect()),
                )
                .unwrap(),
            ))
        };
        for (n, k, m) in [(9, 61, 7), (5, 600, 4)] {
            let (a, b) = (matrix(n, k, 1), matrix(k, m, 2));
            let multiply = |left: Value, right: Value| {
                let used = Cell::new(0usize);
                match run(
                    ArrayFunction::Matmul,
                    ElementType::F64,
                    vec![left, right],
                    1 << 30,
                    &used,
                ) {
                    Ok(Value::Array(product)) => match &product.data {
                        ArrayData::F64(items) => items.clone(),
                        _ => panic!("not f64"),
                    },
                    other => panic!("matmul failed: {other:?}"),
                }
            };
            let whole = multiply(a.clone(), b.clone());
            // Each row on its own.
            for row in 0..n {
                let Value::Array(source) = &a else {
                    unreachable!()
                };
                let ArrayData::F64(items) = &source.data else {
                    unreachable!()
                };
                let single = Value::Array(Shared::new(
                    ArrayValue::new(
                        vec![1, k],
                        ArrayData::F64(items[row * k..(row + 1) * k].to_vec()),
                    )
                    .unwrap(),
                ));
                assert_eq!(
                    multiply(single, b.clone()),
                    whole[row * m..(row + 1) * m].to_vec(),
                    "row {row}"
                );
            }
            // Each column on its own.
            for column in 0..m {
                let Value::Array(source) = &b else {
                    unreachable!()
                };
                let ArrayData::F64(items) = &source.data else {
                    unreachable!()
                };
                let single = Value::Array(Shared::new(
                    ArrayValue::new(
                        vec![k, 1],
                        ArrayData::F64((0..k).map(|p| items[p * m + column]).collect()),
                    )
                    .unwrap(),
                ));
                let got = multiply(a.clone(), single);
                let want: Vec<f64> = (0..n).map(|row| whole[row * m + column]).collect();
                assert_eq!(got, want, "column {column}");
            }
        }
    }

    #[test]
    fn factorize_charges_each_new_key_and_gives_the_charge_back_on_failure() {
        let a = array(ElementType::I64, vec![256], |i| i as i64);
        let output = array_bytes(ElementType::I64, 1, 256);
        // Room for ten keys: the eleventh is refused, and what was held is released.
        let used = Cell::new(0);
        let result = run(
            ArrayFunction::Factorize,
            ElementType::I64,
            vec![a],
            output + 48 * 10,
            &used,
        );
        assert_limit(result, "factorize keys");
        assert_eq!(
            used.get(),
            output,
            "a failed factorize leaves only its output"
        );
    }

    #[test]
    fn join_index_tables_are_charged_and_released() {
        let left = array(ElementType::I64, vec![128], |i| i as i64 % 40);
        let right = array(ElementType::I64, vec![128], |i| i as i64 % 40);
        let args = || vec![left.clone(), right.clone(), Value::Bool(false)];
        let used = Cell::new(0);
        let result = run(
            ArrayFunction::JoinIndex,
            ElementType::I64,
            args(),
            1 << 30,
            &used,
        );
        let Ok(Value::Array(out)) = result else {
            panic!("join_index failed");
        };
        assert_eq!(used.get(), array_bytes(ElementType::I64, 1, out.size()));
        // A budget that holds the output but not the tables raises the limit.
        let tight = Cell::new(0);
        let result = run(
            ArrayFunction::JoinIndex,
            ElementType::I64,
            args(),
            array_bytes(ElementType::I64, 1, out.size()),
            &tight,
        );
        assert_limit(result, "join_index");
    }

    #[test]
    fn a_thousand_argsorts_under_a_small_budget_complete() {
        let a = array(ElementType::I64, vec![64], |i| (i as i64 * 31) % 64);
        let output = array_bytes(ElementType::I64, 1, 64);
        let temporary = 64 * 8;
        let used = Cell::new(0usize);
        let peak = Cell::new(0usize);
        for _ in 0..1000 {
            let mut charge = |bytes: usize| {
                if used.get().saturating_add(bytes) > output + temporary {
                    return Err(("R_ALLOCATION_LIMIT", "limit".to_string()));
                }
                used.set(used.get() + bytes);
                peak.set(peak.get().max(used.get()));
                Ok(())
            };
            let mut release = |bytes: usize| used.set(used.get() - bytes);
            let result = crate::array::apply(
                ArrayFunction::Argsort,
                ElementType::I64,
                &mut [a.clone()],
                &mut charge,
                &mut release,
            );
            assert!(result.is_ok(), "argsort ran out of budget");
            // The kernel releases its own temporary. Its output stays charged until the
            // owner of the budget reclaims it, which the loop stands in for here (the command
            // line does it by measuring live memory).
            assert_eq!(used.get(), output, "the temporary must be released");
            used.set(used.get() - output);
        }
        assert_eq!(
            peak.get(),
            output + temporary,
            "the temporary is charged while the kernel runs"
        );
    }
}

#[cfg(test)]
mod threaded_tests {
    use super::*;
    use crate::parallel::{off_thread_chunks, with_forced_threads};

    const SIZE: usize = 3_000_000;

    fn make<T: Element>(items: Vec<T>) -> Value {
        Value::Array(Shared::new(
            ArrayValue::new(vec![items.len()], T::wrap(items)).expect("array"),
        ))
    }

    fn filled<T: Element>(fill: impl Fn(usize) -> i64) -> Value {
        make(
            (0..SIZE)
                .map(|i| T::from_int(fill(i) as i128).expect("fits"))
                .collect::<Vec<T>>(),
        )
    }

    fn apply(
        function: ArrayFunction,
        element: ElementType,
        mut args: Vec<Value>,
    ) -> Result<Value, ArrayError> {
        let mut charge = |_: usize| Ok(());
        let mut release = |_: usize| {};
        crate::array::apply(function, element, &mut args, &mut charge, &mut release)
    }

    fn bytes<T: Element>(value: &Value) -> Vec<u8> {
        let Value::Array(array) = value else {
            panic!("an array")
        };
        let mut out = Vec::new();
        for item in T::items(&array.data) {
            item.write_le(&mut out);
        }
        out
    }

    fn scalar<T: Element>() -> Value {
        if T::TYPE.is_float() {
            float_value(3.0).expect("finite")
        } else {
            Value::Int(BigInt::from_i64(3))
        }
    }

    fn equals_single_thread<T: Element>(element: ElementType) {
        use ArrayFunction::*;
        let cases = [
            (Add, false),
            (Sub, false),
            (Mul, false),
            (Div, false),
            (AddScalar, true),
            (SubScalar, true),
            (MulScalar, true),
            (DivScalar, true),
        ];
        for (function, with_scalar) in cases {
            for in_place in [false, true] {
                let run = |threads: usize| {
                    let a = filled::<T>(|i| (i % 1000) as i64 + 1);
                    let b = if with_scalar {
                        scalar::<T>()
                    } else {
                        filled::<T>(|i| (i % 97) as i64 + 1)
                    };
                    // A second holder of `a` forces the allocating path.
                    let keep = (!in_place).then(|| a.clone());
                    let result =
                        with_forced_threads(threads, || apply(function, element, vec![a, b]));
                    drop(keep);
                    bytes::<T>(
                        &result.unwrap_or_else(|e| panic!("{function:?} {element:?}: {e:?}")),
                    )
                };
                assert!(
                    run(1) == run(4),
                    "{function:?} {element:?} in_place={in_place}"
                );
            }
        }
    }

    #[test]
    fn threaded_arithmetic_equals_single_thread() {
        equals_single_thread::<f64>(ElementType::F64);
        equals_single_thread::<f32>(ElementType::F32);
        equals_single_thread::<i64>(ElementType::I64);
        equals_single_thread::<i32>(ElementType::I32);
    }

    #[test]
    fn threaded_math_equals_single_thread() {
        for function in [ArrayFunction::Sqrt, ArrayFunction::Exp, ArrayFunction::Sin] {
            let run = |threads: usize| {
                let a = filled::<f64>(|i| (i % 50) as i64);
                bytes::<f64>(
                    &with_forced_threads(threads, || apply(function, ElementType::F64, vec![a]))
                        .expect("ok"),
                )
            };
            assert!(run(1) == run(4), "{function:?}");
        }
    }

    fn message(result: Result<Value, ArrayError>) -> (String, String) {
        let (code, message) = result.expect_err("an error");
        (code.to_string(), message)
    }

    #[test]
    fn threaded_error_index_is_the_first_failure() {
        for in_place in [false, true] {
            let a = filled::<i64>(|i| {
                if i == 2_999_999 || i == 1_500_000 {
                    i64::MAX
                } else {
                    1
                }
            });
            let b = filled::<i64>(|_| 1);
            let keep = (!in_place).then(|| a.clone());
            let result = with_forced_threads(4, || {
                apply(ArrayFunction::Add, ElementType::I64, vec![a, b])
            });
            drop(keep);
            let (code, text) = message(result);
            assert_eq!(code, "R_ARRAY_OVERFLOW");
            assert!(text.contains("element 1500000"), "{text}");

            let a = filled::<f64>(|i| {
                if i == 2_999_999 || i == 1_500_000 {
                    1
                } else {
                    0
                }
            });
            let Value::Array(array) = &a else {
                unreachable!()
            };
            let mut items = f64::items(&array.data).to_vec();
            items[2_999_999] = 1e308;
            items[1_500_000] = 1e308;
            let a = make(items);
            let b = filled::<f64>(|_| 10);
            let keep = (!in_place).then(|| a.clone());
            let result = with_forced_threads(4, || {
                apply(ArrayFunction::Mul, ElementType::F64, vec![a, b])
            });
            drop(keep);
            let (code, text) = message(result);
            assert_eq!(code, "R_FLOAT_NONFINITE", "{text}");
            assert!(text.contains("element 1500000"), "{text}");

            // The same through the scalar path, and a division by zero.
            let a = filled::<i64>(|i| {
                if i == 2_999_999 || i == 1_500_000 {
                    0
                } else {
                    1
                }
            });
            let b = filled::<i64>(|_| 1);
            let keep = (!in_place).then(|| a.clone());
            let result = with_forced_threads(4, || {
                apply(ArrayFunction::Div, ElementType::I64, vec![b, a])
            });
            drop(keep);
            let (_, text) = message(result);
            assert!(text.contains("element 1500000"), "{text}");
        }
    }

    #[test]
    fn shared_operand_is_not_modified() {
        let a = filled::<f64>(|i| (i % 10) as i64);
        let before = bytes::<f64>(&a);
        let holder = a.clone();
        let b = filled::<f64>(|_| 2);
        let result = with_forced_threads(4, || {
            apply(ArrayFunction::Add, ElementType::F64, vec![a, b])
        });
        assert!(result.is_ok());
        assert!(bytes::<f64>(&holder) == before);
    }

    #[test]
    fn large_kernels_fan_out_and_small_ones_do_not() {
        use ArrayFunction::*;
        for (function, in_place) in [
            (Add, false),
            (Add, true),
            (AddScalar, false),
            (AddScalar, true),
            (Sqrt, true),
            (Sqrt, false),
        ] {
            let a = filled::<f64>(|i| (i % 10) as i64);
            let keep = (!in_place).then(|| a.clone());
            let args = match function {
                AddScalar => vec![a, scalar::<f64>()],
                Add => vec![a, filled::<f64>(|_| 1)],
                _ => vec![a],
            };
            // Another test may hold the pool, in which case the caller does everything; the
            // call then runs again, since an idle pool must hand some chunk to a worker.
            let mut args = Some(args);
            let mut fanned = false;
            for attempt in 0..200 {
                let before = off_thread_chunks();
                let this = match (attempt, args.take()) {
                    (0, Some(first)) => first,
                    _ => {
                        let a = filled::<f64>(|i| (i % 10) as i64);
                        match function {
                            AddScalar => vec![a, scalar::<f64>()],
                            Add => vec![a, filled::<f64>(|_| 1)],
                            _ => vec![a],
                        }
                    }
                };
                with_forced_threads(4, || apply(function, ElementType::F64, this)).expect("ok");
                if off_thread_chunks() > before {
                    fanned = true;
                    break;
                }
            }
            drop(keep);
            assert!(
                fanned,
                "{function:?} in_place={in_place} never reached a worker"
            );
        }
        let before = off_thread_chunks();
        let small = make(vec![1.0f64; 1000]);
        apply(Add, ElementType::F64, vec![small.clone(), small]).expect("ok");
        assert_eq!(off_thread_chunks(), before);
    }
}

#[cfg(test)]
mod radix_tests {
    use super::*;

    fn bits<T: Element>(items: &[T]) -> Vec<u8> {
        let mut out = Vec::new();
        for item in items {
            item.write_le(&mut out);
        }
        out
    }

    /// A deterministic stream of 64-bit values.
    fn stream(seed: u64) -> impl FnMut() -> u64 {
        let mut state = seed;
        move || {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            state >> 11
        }
    }

    fn radix<T: Numeric>(items: &[T]) -> (Vec<T>, Vec<i64>) {
        let mut charge = |_: usize| Ok(());
        let mut held = 0;
        (
            radix_sort_stable(items, &mut charge, &mut held).expect("sort"),
            radix_argsort_stable(items, &mut charge, &mut held).expect("argsort"),
        )
    }

    /// Both outputs equal the comparison sort's, bit for bit.
    fn assert_matches_reference<T: Numeric>(items: &[T]) {
        let reference = comparison_order(items);
        let expected_order: Vec<i64> = reference.iter().map(|&i| i as i64).collect();
        let expected: Vec<T> = reference.iter().map(|&i| items[i]).collect();
        let (sorted, order) = radix(items);
        assert_eq!(order, expected_order, "argsort");
        assert_eq!(bits(&sorted), bits(&expected), "sort");
    }

    /// Many duplicates, negatives where the type has them, and both ends of the range.
    fn integers<T: Numeric>() -> Vec<T> {
        let signed = T::from_int(-1).is_some();
        let mut next = stream(7);
        let mut items: Vec<T> = (0..200_000)
            .map(|_| {
                let r = (next() % 200) as i128;
                T::from_int(if signed { r - 100 } else { r }).expect("fits")
            })
            .collect();
        let (mut low, mut high) = (0i128, 0i128);
        for exponent in 0..=64 {
            for value in [1i128 << exponent, -(1i128 << exponent)] {
                for candidate in [value - 1, value, value + 1] {
                    if T::from_int(candidate).is_some() {
                        low = low.min(candidate);
                        high = high.max(candidate);
                    }
                }
            }
        }
        // Spread across the whole range as well, so every key byte varies.
        let span = (high - low) as u128 + 1;
        for _ in 0..50_000 {
            let r = ((next() as u128) << 11 | next() as u128) % span;
            items.push(T::from_int(low + r as i128).expect("fits"));
        }
        for extreme in [low, high, low, high, 0] {
            let at = (next() as usize) % items.len();
            items.insert(at, T::from_int(extreme).expect("fits"));
        }
        items
    }

    #[test]
    fn radix_sort_equals_the_comparison_sort() {
        assert_matches_reference(&integers::<i8>());
        assert_matches_reference(&integers::<i16>());
        assert_matches_reference(&integers::<i32>());
        assert_matches_reference(&integers::<i64>());
        assert_matches_reference(&integers::<u8>());
        assert_matches_reference(&integers::<u16>());
        assert_matches_reference(&integers::<u32>());
        assert_matches_reference(&integers::<u64>());
        let mut next = stream(11);
        let f64s: Vec<f64> = (0..200_000)
            .map(|i| match next() % 4 {
                0 => ((next() % 400) as f64 - 200.0) / 8.0,
                1 => f64::from_bits(next() << 12 | next() >> 40) % 1.0e300,
                2 => -(next() as f64) / 3.0,
                _ if i % 2 == 0 => 0.0,
                _ => -0.0,
            })
            .filter(|value| value.is_finite())
            .collect();
        assert_matches_reference(&f64s);
        let f32s: Vec<f32> = f64s
            .iter()
            .map(|&v| v as f32)
            .filter(|v| v.is_finite())
            .collect();
        assert_matches_reference(&f32s);
        let mut extremes = vec![
            f64::MAX,
            f64::MIN,
            f64::MIN_POSITIVE,
            -f64::MIN_POSITIVE,
            5e-324,
            -5e-324,
        ];
        extremes.extend(f64s.iter().take(2000));
        assert_matches_reference(&extremes);
    }

    #[test]
    fn radix_key_order_matches_value_order_at_the_edges() {
        fn check<T: Numeric>(values: &[T]) {
            for pair in values.windows(2) {
                assert!(
                    pair[0].radix_key() < pair[1].radix_key(),
                    "{:?} before {:?}",
                    pair[0].to_f64(),
                    pair[1].to_f64()
                );
            }
        }
        check::<i8>(&[i8::MIN, -1, 0, 1, i8::MAX]);
        check::<i16>(&[i16::MIN, -1, 0, 1, i16::MAX]);
        check::<i32>(&[i32::MIN, -1, 0, 1, i32::MAX]);
        check::<i64>(&[i64::MIN, -1, 0, 1, i64::MAX]);
        check::<u8>(&[0, 1, u8::MAX]);
        check::<u64>(&[0, 1, u64::MAX]);
        check::<f64>(&[
            f64::MIN,
            -1.5,
            -f64::MIN_POSITIVE,
            0.0,
            f64::MIN_POSITIVE,
            1.5,
            f64::MAX,
        ]);
        check::<f32>(&[
            f32::MIN,
            -1.5,
            -f32::MIN_POSITIVE,
            0.0,
            f32::MIN_POSITIVE,
            1.5,
            f32::MAX,
        ]);
        assert_eq!((-0.0f64).radix_key(), 0.0f64.radix_key());
        assert_eq!((-0.0f32).radix_key(), 0.0f32.radix_key());
    }

    #[test]
    fn radix_sort_keeps_the_order_of_signed_zeros() {
        let pattern = [0.0f64, -0.0, 1.0, -0.0, 0.0];
        let items: Vec<f64> = pattern.iter().copied().cycle().take(5 * 400).collect();
        assert!(items.len() > RADIX_MIN_LEN);
        assert_matches_reference(&items);
        let (sorted, _) = radix(&items);
        // The zeros come first, in their input order.
        let zeros: Vec<u64> = sorted.iter().take(1600).map(|v| v.to_bits()).collect();
        let input: Vec<u64> = items
            .iter()
            .filter(|v| **v == 0.0)
            .map(|v| v.to_bits())
            .collect();
        assert_eq!(zeros, input);
    }

    #[test]
    fn radix_argsort_is_stable_for_equal_keys() {
        // Ten distinct keys over 100,000 elements, in both argsort paths (the packed one for
        // four key bytes or fewer, the position sort for eight).
        fn check<T: Numeric>(items: &[T]) {
            let (_, order) = radix(items);
            assert_eq!(order.len(), items.len());
            for pair in order.windows(2) {
                let (a, b) = (items[pair[0] as usize], items[pair[1] as usize]);
                assert!(a < b || (a == b && pair[0] < pair[1]), "{pair:?}");
            }
        }
        let keys = |i: usize| ((i * 7919) % 10) as i64 - 5;
        check(&(0..100_000).map(|i| keys(i) as i32).collect::<Vec<_>>());
        check(&(0..100_000).map(keys).collect::<Vec<_>>());
    }

    /// The pass list itself: only the bytes that vary get a pass.
    #[test]
    fn radix_passes_skip_constant_bytes() {
        let items: Vec<u64> = (0..2_000u64)
            .map(|i| ((i % 251) << 56) | 0x0012_3456_7800 | (i * 7 % 256))
            .collect();
        let mut charge = |_: usize| Ok(());
        let mut held = 0;
        let passes = radix_passes::<u64>(items.len(), &mut charge, &mut held, |each| {
            items.iter().for_each(|item| each(item.radix_key()))
        })
        .expect("passes");
        let shifts: Vec<u32> = passes.iter().map(|(shift, _)| *shift).collect();
        assert_eq!(shifts, vec![0, 56], "only the two varying bytes get a pass");
    }

    #[test]
    fn radix_skips_constant_bytes_and_still_sorts() {
        // Keys that differ only in byte 0 and byte 7: the six middle bytes are constant.
        let mut next = stream(11);
        let items: Vec<u64> = (0..20_000)
            .map(|_| {
                let r = next();
                ((r & 0xff) << 56) | 0x0000_0012_3456_7800 | ((r >> 8) & 0xff)
            })
            .collect();
        assert_matches_reference(&items);
        // The same shape through the packed argsort path (four key bytes).
        let small: Vec<u32> = items
            .iter()
            .map(|v| ((v >> 56) as u32) << 24 | (*v & 0xff) as u32 | 0x0012_3400)
            .collect();
        assert_matches_reference(&small);
    }

    /// Total bytes charged by the radix sort and argsort of `items`, and what stays held.
    fn charged<T: Numeric>(items: &[T]) -> (usize, usize, usize, usize) {
        let total = std::cell::Cell::new(0usize);
        let mut charge = |bytes: usize| {
            total.set(total.get() + bytes);
            Ok(())
        };
        let mut held = 0;
        radix_sort_stable(items, &mut charge, &mut held).expect("sort");
        let sort = (total.get(), held);
        total.set(0);
        let mut held = 0;
        radix_argsort_stable(items, &mut charge, &mut held).expect("argsort");
        (sort.0, sort.1, total.get(), held)
    }

    /// Sort charges its scratch buffer and its output; argsort charges no more than the
    /// comparison sort did, eight bytes per element of scratch and eight of output, for every
    /// element type.
    #[test]
    fn the_radix_sorts_charge_what_the_comparison_sort_did() {
        fn check<T: Numeric>(items: Vec<T>) {
            let len = items.len();
            let element = array_bytes(T::TYPE, 1, len);
            let index = array_bytes(ElementType::I64, 1, len);
            let histograms = T::KEY_BYTES * 2048;
            let (sort_total, sort_held, arg_total, arg_held) = charged(&items);
            assert_eq!(
                sort_total,
                2 * element + histograms,
                "sort: scratch, output, histograms"
            );
            assert_eq!(
                sort_held,
                element + histograms,
                "sort: scratch and histograms held"
            );
            assert_eq!(
                arg_held,
                index + histograms,
                "argsort: scratch and histograms held"
            );
            assert_eq!(
                arg_total,
                2 * index + histograms,
                "argsort: scratch, output, histograms"
            );
            // Everything beyond the histograms (a constant) is the 16 bytes per element.
            assert!(
                arg_total - histograms <= 2 * len * size_of::<usize>() + 2 * (index - 8 * len),
                "argsort stays within 16 bytes per element plus the headers"
            );
        }
        let n = 4096;
        check((0..n).map(|i| (i * 7 % 101) as i8).collect::<Vec<_>>());
        check((0..n).map(|i| (i * 7 % 101) as i16).collect::<Vec<_>>());
        check((0..n).map(|i| i * 7 % 101).collect::<Vec<_>>());
        check((0..n).map(|i| (i * 7 % 101) as i64).collect::<Vec<_>>());
        check((0..n).map(|i| (i * 7 % 101) as u8).collect::<Vec<_>>());
        check((0..n).map(|i| (i * 7 % 101) as u32).collect::<Vec<_>>());
        check((0..n).map(|i| (i * 7 % 101) as u64).collect::<Vec<_>>());
        check(
            (0..n)
                .map(|i| (i * 7 % 101) as f32 / 4.0)
                .collect::<Vec<_>>(),
        );
        check(
            (0..n)
                .map(|i| (i * 7 % 101) as f64 / 4.0)
                .collect::<Vec<_>>(),
        );
    }

    fn make<T: Element>(items: Vec<T>) -> Value {
        Value::Array(Shared::new(
            ArrayValue::new(vec![items.len()], T::wrap(items)).expect("array"),
        ))
    }

    fn through_apply<T: Numeric>(function: ArrayFunction, items: &[T]) -> Value {
        let mut charge = |_: usize| Ok(());
        let mut release = |_: usize| {};
        crate::array::apply(
            function,
            T::TYPE,
            &mut [make(items.to_vec())],
            &mut charge,
            &mut release,
        )
        .expect("applied")
    }

    /// `sort` and `argsort` through the public entry point equal the comparison sort.
    fn assert_apply_matches_reference<T: Numeric>(items: &[T]) {
        let reference = comparison_order(items);
        let expected: Vec<T> = reference.iter().map(|&i| items[i]).collect();
        let Value::Array(sorted) = through_apply(ArrayFunction::Sort, items) else {
            panic!("an array")
        };
        assert_eq!(bits(T::items(&sorted.data)), bits(&expected), "sort");
        let Value::Array(order) = through_apply(ArrayFunction::Argsort, items) else {
            panic!("an array")
        };
        let expected: Vec<i64> = reference.iter().map(|&i| i as i64).collect();
        assert_eq!(i64::items(&order.data), &expected[..], "argsort");
    }

    #[test]
    fn the_threshold_and_its_neighbours_match_the_comparison_sort() {
        for len in [1023, 1024, 1025] {
            let mut next = stream(len as u64);
            let ints: Vec<i32> = (0..len).map(|_| (next() % 61) as i32 - 30).collect();
            assert_apply_matches_reference(&ints);
            let floats: Vec<f64> = (0..len)
                .map(|i| match next() % 3 {
                    0 => 0.0,
                    1 if i % 2 == 0 => -0.0,
                    _ => (next() % 41) as f64 / 8.0 - 2.0,
                })
                .collect();
            assert_apply_matches_reference(&floats);
        }
    }

    #[test]
    fn an_array_of_equal_elements_skips_every_pass_and_keeps_its_order() {
        let ints = vec![7i64; 5000];
        assert_apply_matches_reference(&ints);
        let (sorted, order) = radix(&ints);
        assert_eq!(sorted, ints);
        assert!(order.iter().enumerate().all(|(i, &p)| p == i as i64));
        let floats = vec![-2.5f64; 5000];
        assert_apply_matches_reference(&floats);
        // Only the zeros differ in sign: one key, no pass.
        let zeros: Vec<f64> = (0..5000)
            .map(|i| if i % 3 == 0 { -0.0 } else { 0.0 })
            .collect();
        assert_apply_matches_reference(&zeros);
    }

    #[test]
    fn one_varying_middle_byte_is_sorted_by_that_byte() {
        let mut next = stream(99);
        // Only byte 1 of the key varies for these i32 values; i64 and u32 likewise.
        let a: Vec<i32> = (0..5000).map(|_| ((next() % 200) as i32) << 8).collect();
        assert_apply_matches_reference(&a);
        let b: Vec<i64> = (0..5000).map(|_| ((next() % 200) as i64) << 24).collect();
        assert_apply_matches_reference(&b);
        let c: Vec<u32> = (0..5000).map(|_| ((next() % 200) as u32) << 16).collect();
        assert_apply_matches_reference(&c);
    }
}

#[cfg(test)]
mod rolling_tests {
    use super::*;

    fn array(data: ArrayData, len: usize) -> Value {
        Value::Array(Shared::new(ArrayValue {
            shape: vec![len],
            data,
        }))
    }

    /// Rows enough to slide on several threads give the extreme each window holds.
    #[test]
    fn a_long_rolling_extreme_is_that_of_each_window() {
        let n = 400_000usize;
        let values: Vec<f64> = (0..n).map(|row| ((row * 7919) % 10_007) as f64).collect();
        let present: Vec<i64> = (0..n).map(|row| i64::from(row % 11 != 0)).collect();
        for width in [1usize, 10, 997] {
            let mut bounds: Vec<i64> = (0..n)
                .map(|row| row.saturating_sub(width - 1) as i64)
                .collect();
            bounds.extend((0..n).map(|row| row as i64 + 1));
            bounds.extend(&present);
            let args = [
                array(ArrayData::F64(values.clone()), n),
                array(ArrayData::I64(bounds), 3 * n),
                array(ArrayData::F64(vec![1.0]), 1),
            ];
            let out = rolling(ArrayFunction::RollingMax, &args, &mut |_| Ok(()))
                .unwrap_or_else(|_| panic!("the rolling maximum"));
            let Value::Array(out) = out else {
                panic!("an array")
            };
            let ArrayData::F64(out) = &out.data else {
                panic!("floats")
            };
            for row in (0..n).step_by(373) {
                let from = row.saturating_sub(width - 1);
                let best = (from..=row)
                    .filter(|at| present[*at] != 0)
                    .map(|at| values[at])
                    .fold(None, |best: Option<f64>, v| {
                        Some(best.map_or(v, |b| b.max(v)))
                    });
                assert_eq!(out[n + row], f64::from(u8::from(best.is_some())));
                assert_eq!(out[row], best.unwrap_or(0.0));
            }
        }
    }
}

#[cfg(test)]
mod fold_groups_tests {
    use super::fold_groups;

    /// The slots are those of one pass, and the failure the one at the lowest row, whatever the
    /// number of threads.
    #[test]
    fn threads_do_not_change_the_groups() {
        let codes: Vec<i64> = (0..300_000)
            .map(|row| (row / 7 + row / 1000 * 3) as i64)
            .collect();
        let groups = *codes.last().unwrap() as usize + 5;
        let items: Vec<f64> = (0..codes.len())
            .map(|row| 1.0 / (row as f64 + 1.0))
            .collect();
        let run = |threads: usize, fail_from: usize| {
            crate::parallel::with_forced_threads(threads, || {
                let mut sums = vec![0.0f64; groups];
                let done = fold_groups(&codes, &mut sums, |sum, row| {
                    if row >= fail_from && row % 3 == 0 {
                        return Err(row);
                    }
                    *sum += items[row];
                    Ok(())
                });
                (
                    done,
                    sums.iter().map(|sum| sum.to_bits()).collect::<Vec<_>>(),
                )
            })
        };
        assert_eq!(run(1, usize::MAX), run(6, usize::MAX));
        for fail_from in [0, 5, 100_000, 299_999] {
            assert_eq!(run(1, fail_from).0, run(6, fail_from).0, "{fail_from}");
        }
    }
}
