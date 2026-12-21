use bumpalo::collections::Vec as BumpVec;
use num_traits::ToPrimitive;
use std::cmp::Ordering;
use ts_aot_core::{MAX_DENSE_ARRAY_LEN, canonical_integer_index};

use crate::arena::Ctx;
use crate::array_handle::Array;
use crate::host::__ts_aot_throw;
use crate::string::JsString;

pub trait ArrayLen {
    fn view_len(&self) -> usize;
}

pub trait ArrayView: ArrayLen {
    type Item: Clone;

    fn view_get(&self, index: usize) -> Option<Self::Item>;

    fn view_clone_to<'a>(&self, arena: &'a bumpalo::Bump) -> BumpVec<'a, Self::Item> {
        BumpVec::from_iter_in((0..self.view_len()).filter_map(|i| self.view_get(i)), arena)
    }
}

impl<T> ArrayLen for [T] {
    fn view_len(&self) -> usize {
        self.len()
    }
}

impl<T, const N: usize> ArrayLen for [T; N] {
    fn view_len(&self) -> usize {
        self.len()
    }
}

impl<T> ArrayLen for BumpVec<'_, T> {
    fn view_len(&self) -> usize {
        self.len()
    }
}

impl<T> ArrayLen for Vec<T> {
    fn view_len(&self) -> usize {
        self.len()
    }
}

impl<T: Clone> ArrayView for [T] {
    type Item = T;

    fn view_get(&self, index: usize) -> Option<T> {
        self.get(index).cloned()
    }
}

impl<T: Clone, const N: usize> ArrayView for [T; N] {
    type Item = T;

    fn view_get(&self, index: usize) -> Option<T> {
        self.get(index).cloned()
    }
}

impl<T: Clone> ArrayView for BumpVec<'_, T> {
    type Item = T;

    fn view_get(&self, index: usize) -> Option<T> {
        self.get(index).cloned()
    }
}

impl<T: Clone> ArrayView for Vec<T> {
    type Item = T;

    fn view_get(&self, index: usize) -> Option<T> {
        self.get(index).cloned()
    }
}

fn validate_dense_len(len: i64, fn_name: &str) {
    if len < 0 || len >= i64::from(MAX_DENSE_ARRAY_LEN) {
        __ts_aot_throw(format!(
            "{fn_name}: out-of-range length {len} \
             (expected 0 <= len < {MAX_DENSE_ARRAY_LEN}, the AOT dense-Vec cap; \
             lengths above this would attempt to allocate billions of bytes and OOM)"
        ));
    }
}

#[must_use]
pub fn __ts_aot_array_create<'a, T>(ctx: &Ctx<'a>, elements: BumpVec<'a, T>) -> Array<'a, T> {
    Array::new(ctx, elements)
}

#[must_use]
pub fn __ts_aot_array_create_with_len<'a, T: Default + Clone>(
    ctx: &Ctx<'a>,
    len: i64,
) -> Array<'a, T> {
    validate_dense_len(len, "__ts_aot_array_create_with_len");
    let n = usize::try_from(len).expect("checked above");
    let mut out = BumpVec::with_capacity_in(n, ctx.arena);
    out.resize(n, T::default());
    Array::new(ctx, out)
}

#[must_use]
pub fn __ts_aot_array_concat<'a, T: Clone>(
    ctx: &Ctx<'a>,
    parts: BumpVec<'a, Array<'a, T>>,
) -> Array<'a, T> {
    let total: usize = parts.iter().map(Array::len).sum();
    let cap = usize::try_from(MAX_DENSE_ARRAY_LEN).unwrap_or(usize::MAX);
    if total >= cap {
        __ts_aot_throw(format!(
            "RangeError: __ts_aot_array_concat allocation failed (out of memory) for {total} elements"
        ));
    }
    let mut out = BumpVec::with_capacity_in(total, ctx.arena);
    for part in parts {
        out.extend_from_slice(&part.contents());
    }
    Array::new(ctx, out)
}

#[must_use]
pub fn __ts_aot_array_hole<'a, T: Default>(ctx: &Ctx<'a>) -> Array<'a, T> {
    let mut out = BumpVec::with_capacity_in(1, ctx.arena);
    out.push(T::default());
    Array::new(ctx, out)
}

pub fn __ts_aot_array_push<A: ArraySetLen>(arr: &mut A, item: A::Item) -> i64 {
    arr.push_item(item);
    i64::try_from(arr.current_len()).unwrap_or(0)
}

#[must_use]
pub fn __ts_aot_array_from<'a, T: Clone>(
    ctx: &Ctx<'a>,
    arr: &(impl ArrayView<Item = T> + ?Sized),
) -> Array<'a, T> {
    Array::new(ctx, arr.view_clone_to(ctx.arena))
}

#[must_use]
pub fn __ts_aot_array_from_string<'a>(ctx: &Ctx<'a>, s: &JsString<'_>) -> Array<'a, JsString<'a>> {
    Array::new(
        ctx,
        BumpVec::from_iter_in(
            char::decode_utf16(s.units_iter()).map(|result| match result {
                Ok(c) => JsString::Valid(ctx.arena.alloc_str(&c.to_string())),
                Err(e) => JsString::Raw(ctx.arena.alloc_slice_copy(&[e.unpaired_surrogate()])),
            }),
            ctx.arena,
        ),
    )
}

#[must_use]
pub fn __ts_aot_array_from_mapped<'a, T, R, F>(
    ctx: &Ctx<'a>,
    arr: &(impl ArrayView<Item = T> + ?Sized),
    mut mapfn: F,
) -> Array<'a, R>
where
    T: Clone,
    F: FnMut(T, i64) -> R,
{
    let mut out = BumpVec::with_capacity_in(arr.view_len(), ctx.arena);
    for i in 0..arr.view_len() {
        let item = arr
            .view_get(i)
            .expect("view_get is never None below view_len");
        out.push(mapfn(item, i64::try_from(i).unwrap_or(0)));
    }
    Array::new(ctx, out)
}

#[must_use]
pub fn __ts_aot_array_from_length_mapped<'a, T, R, F>(
    ctx: &Ctx<'a>,
    len: i64,
    mut mapfn: F,
) -> Array<'a, R>
where
    T: Default,
    F: FnMut(T, i64) -> R,
{
    validate_dense_len(len, "__ts_aot_array_from_length_mapped");
    let n = usize::try_from(len).expect("checked above");
    let mut out = BumpVec::with_capacity_in(n, ctx.arena);
    for i in 0..n {
        out.push(mapfn(T::default(), i64::try_from(i).unwrap_or(0)));
    }
    Array::new(ctx, out)
}

#[must_use]
pub fn __ts_aot_array_get<T: Clone>(
    arr: &(impl ArrayView<Item = T> + ?Sized),
    idx: i64,
) -> Option<T> {
    let i = usize::try_from(idx).ok()?;
    arr.view_get(i)
}

#[must_use]
pub fn __ts_aot_array_read<T: Clone>(arr: &(impl ArrayView<Item = T> + ?Sized), idx: i64) -> T {
    match __ts_aot_array_get(arr, idx) {
        Some(value) => value,
        None => __ts_aot_throw(format!(
            "RangeError: the AOT array cannot read index {idx} while its length is {}: JavaScript \
             answers `undefined` for an index the array does not hold, and the dense element type \
             cannot represent that absence; declare the element type as `T | undefined`, or read \
             through `arr[i] ?? fallback`",
            arr.view_len()
        )),
    }
}

#[must_use]
pub fn __ts_aot_array_get_or_default<T: Clone + Default>(
    arr: &(impl ArrayView<Item = T> + ?Sized),
    idx: i64,
) -> T {
    let Ok(i) = usize::try_from(idx) else {
        return T::default();
    };
    arr.view_get(i).unwrap_or_default()
}

#[must_use]
pub fn __ts_aot_array_set<A>(arr: &mut A, idx: i64, value: A::Item) -> bool
where
    A: ArraySetLen,
{
    let Ok(i) = usize::try_from(idx) else {
        __ts_aot_throw(format!(
            "RangeError: invalid array index {idx}: an AOT array index must be a non-negative \
             integer"
        ));
    };
    let len = arr.current_len();
    match i.cmp(&len) {
        Ordering::Less => {
            arr.set_item(i, value);
            true
        }
        Ordering::Equal => {
            if i + 1 >= MAX_DENSE_ARRAY_LEN as usize {
                __ts_aot_throw(format!(
                    "RangeError: the AOT array cannot grow past its dense cap of \
                     {MAX_DENSE_ARRAY_LEN} elements"
                ));
            }
            arr.push_item(value);
            true
        }
        Ordering::Greater => __ts_aot_throw(format!(
            "RangeError: the AOT array cannot assign index {i} while its length is {len}: growing \
             it would create holes, and the dense element type cannot represent them"
        )),
    }
}

#[must_use]
pub fn __ts_aot_array_len(arr: &(impl ArrayLen + ?Sized)) -> f64 {
    f64::from(u32::try_from(arr.view_len()).unwrap_or(u32::MAX))
}

pub const MAX_ARRAY_INDEX_EXCLUSIVE: f64 = 4_294_967_295.0;

#[must_use]
pub fn __ts_aot_array_index(index: f64) -> i64 {
    if !index.is_finite()
        || index.fract() != 0.0
        || index < 0.0
        || index >= MAX_ARRAY_INDEX_EXCLUSIVE
    {
        __ts_aot_throw(format!(
            "TypeError: {index} is not a valid array index: JavaScript spells an array index as an \
             integer in 0..4294967295, so a fractional, negative, NaN, or out-of-range number is a \
             non-index property, and the dense AOT array has no properties to hold it"
        ));
    }
    let Some(value) = index.to_i64() else {
        __ts_aot_throw(format!(
            "TypeError: {index} is not a valid array index: the AOT array index must fit an i64"
        ));
    };
    value
}

const ABSENT_ARRAY_INDEX: i64 = -1;

#[must_use]
pub fn __ts_aot_array_index_or_absent(index: f64) -> i64 {
    if !index.is_finite()
        || index.fract() != 0.0
        || index < 0.0
        || index >= MAX_ARRAY_INDEX_EXCLUSIVE
    {
        return ABSENT_ARRAY_INDEX;
    }
    index.to_i64().unwrap_or(ABSENT_ARRAY_INDEX)
}

#[must_use]
pub fn __ts_aot_array_has_index(arr: &(impl ArrayLen + ?Sized), index: i64) -> bool {
    usize::try_from(index).is_ok_and(|index| index < arr.view_len())
}

#[must_use]
pub fn __ts_aot_array_index_of<T: PartialEq>(
    arr: &(impl ArrayView<Item = T> + ?Sized),
    needle: &T,
    from: i64,
) -> f64 {
    let len = arr.view_len();
    let start = if from < 0 {
        i64::try_from(len)
            .unwrap_or(i64::MAX)
            .saturating_add(from)
            .max(0)
    } else {
        from
    };
    let Ok(start) = usize::try_from(start) else {
        return -1.0;
    };
    for index in start..len {
        if arr.view_get(index).is_some_and(|value| value == *needle) {
            return f64::from(u32::try_from(index).unwrap_or(u32::MAX));
        }
    }
    -1.0
}

const ARRAY_PROTOTYPE_MEMBERS: &[&str] = &[
    "__defineGetter__",
    "__defineSetter__",
    "__lookupGetter__",
    "__lookupSetter__",
    "at",
    "concat",
    "constructor",
    "copyWithin",
    "entries",
    "every",
    "fill",
    "filter",
    "find",
    "findIndex",
    "findLast",
    "findLastIndex",
    "flat",
    "flatMap",
    "forEach",
    "hasOwnProperty",
    "includes",
    "indexOf",
    "isPrototypeOf",
    "join",
    "keys",
    "lastIndexOf",
    "map",
    "pop",
    "propertyIsEnumerable",
    "push",
    "reduce",
    "reduceRight",
    "reverse",
    "shift",
    "slice",
    "some",
    "sort",
    "splice",
    "toLocaleString",
    "toReversed",
    "toSorted",
    "toSpliced",
    "toString",
    "unshift",
    "valueOf",
    "values",
    "with",
    "__proto__",
];

#[must_use]
pub fn __ts_aot_array_has_key(arr: &(impl ArrayLen + ?Sized), key: &JsString<'_>) -> bool {
    let text = key.to_string_lossy();
    if text == "length" || ARRAY_PROTOTYPE_MEMBERS.contains(&text.as_str()) {
        return true;
    }
    match canonical_integer_index(&text) {
        Some(index) => usize::try_from(index).is_ok_and(|index| index < arr.view_len()),
        None => false,
    }
}

pub trait ArraySetLen {
    type Item;

    fn current_len(&self) -> usize;

    fn truncate_to(&mut self, len: usize);

    fn push_item(&mut self, value: Self::Item);

    fn set_item(&mut self, idx: usize, value: Self::Item);
}

impl<T> ArraySetLen for BumpVec<'_, T> {
    type Item = T;

    fn current_len(&self) -> usize {
        self.len()
    }

    fn truncate_to(&mut self, len: usize) {
        self.truncate(len);
    }

    fn push_item(&mut self, value: T) {
        self.push(value);
    }

    fn set_item(&mut self, idx: usize, value: T) {
        self[idx] = value;
    }
}

impl<T> ArraySetLen for Vec<T> {
    type Item = T;

    fn current_len(&self) -> usize {
        self.len()
    }

    fn truncate_to(&mut self, len: usize) {
        self.truncate(len);
    }

    fn push_item(&mut self, value: T) {
        self.push(value);
    }

    fn set_item(&mut self, idx: usize, value: T) {
        self[idx] = value;
    }
}

impl<A> ArraySetLen for &mut A
where
    A: ArraySetLen + ?Sized,
{
    type Item = A::Item;

    fn current_len(&self) -> usize {
        (**self).current_len()
    }

    fn truncate_to(&mut self, len: usize) {
        (**self).truncate_to(len);
    }

    fn push_item(&mut self, value: Self::Item) {
        (**self).push_item(value);
    }

    fn set_item(&mut self, idx: usize, value: Self::Item) {
        (**self).set_item(idx, value);
    }
}

fn array_length_value(len: f64) -> usize {
    if !len.is_finite() || len < 0.0 || len.fract() != 0.0 || len >= 4_294_967_296.0 {
        __ts_aot_throw(format!("RangeError: Invalid array length: {len}"));
    }
    let Some(len) = len.to_usize() else {
        __ts_aot_throw(format!("RangeError: Invalid array length: {len}"));
    };
    len
}
pub trait ArrayIntegerElement: Sized {
    fn from_array_f64(value: f64) -> Self;
}

#[must_use]
pub fn __ts_aot_array_integer_element<T: ArrayIntegerElement>(value: f64) -> T {
    T::from_array_f64(value)
}

#[must_use]
pub fn __ts_aot_array_integer_element_from<T, S>(value: S) -> T
where
    T: TryFrom<S>,
    S: Copy + core::fmt::Display,
{
    match T::try_from(value) {
        Ok(value) => value,
        Err(_) => __ts_aot_throw(format!(
            "RangeError: {value} cannot be stored in an integer type: the value is \
             not an integer this type can represent"
        )),
    }
}

#[must_use]
pub fn __ts_aot_unsigned_difference<T, S>(left: S, right: S) -> T
where
    T: TryFrom<S>,
    S: Copy + PartialOrd + core::ops::Sub<Output = S> + core::fmt::Display,
{
    if right > left {
        __ts_aot_throw(format!(
            "RangeError: {left} - {right} cannot be stored in an unsigned integer type: the \
             result is negative"
        ));
    }
    __ts_aot_array_integer_element_from::<T, S>(left - right)
}

macro_rules! impl_array_integer_element {
    ($ty:ty, $low:expr, $high:expr, $convert:ident) => {
        impl ArrayIntegerElement for $ty {
            fn from_array_f64(value: f64) -> Self {
                if value == 0.0 && value.is_sign_negative() {
                    __ts_aot_throw(
                        "RangeError: -0 cannot be stored in an integer array element: JavaScript \
                         numbers keep the sign of a zero and an integer type has no negative zero, \
                         so the sign would be silently lost"
                            .to_owned(),
                    );
                }
                let in_range =
                    value.is_finite() && value.fract() == 0.0 && ($low..$high).contains(&value);
                if !in_range {
                    __ts_aot_throw(format!(
                        "RangeError: {value} cannot be stored in an integer type: the value is \
                         not an integer this type can represent"
                    ));
                }
                value
                    .$convert()
                    .expect("the range check above admits every value of this type")
            }
        }
    };
}

impl_array_integer_element!(i8, -128.0, 128.0, to_i8);
impl_array_integer_element!(i16, -32_768.0, 32_768.0, to_i16);
impl_array_integer_element!(i32, -2_147_483_648.0, 2_147_483_648.0, to_i32);
impl_array_integer_element!(
    i64,
    -9_223_372_036_854_775_808.0,
    9_223_372_036_854_775_808.0,
    to_i64
);
impl_array_integer_element!(u8, 0.0, 256.0, to_u8);
impl_array_integer_element!(u16, 0.0, 65_536.0, to_u16);
impl_array_integer_element!(u32, 0.0, 4_294_967_296.0, to_u32);
impl_array_integer_element!(u64, 0.0, 18_446_744_073_709_551_616.0, to_u64);

#[must_use]
pub fn __ts_aot_array_truncate<A: ArraySetLen>(arr: &mut A, len: f64) -> f64 {
    let target = array_length_value(len);
    if target > arr.current_len() {
        __ts_aot_throw(format!(
            "RangeError: the AOT array cannot extend to length {target}: its dense element type \
             cannot represent holes"
        ));
    }
    arr.truncate_to(target);
    len
}

#[must_use]
pub fn __ts_aot_array_own_keys<'a>(
    ctx: &Ctx<'a>,
    arr: &(impl ArrayLen + ?Sized),
    include_length: bool,
) -> Array<'a, JsString<'a>> {
    let mut keys: BumpVec<'a, JsString<'a>> = BumpVec::from_iter_in(
        (0..arr.view_len()).map(|i| JsString::Valid(ctx.arena.alloc_str(&i.to_string()))),
        ctx.arena,
    );
    if include_length {
        keys.push(JsString::Valid("length"));
    }
    Array::new(ctx, keys)
}

pub struct TsArrayMarker;

pub trait IsArray {
    fn is_array(&self) -> bool;
}

impl<T> IsArray for BumpVec<'_, T> {
    fn is_array(&self) -> bool {
        true
    }
}

impl IsArray for TsArrayMarker {
    fn is_array(&self) -> bool {
        true
    }
}

#[must_use]
pub fn __ts_aot_array_is_array<T: IsArray + ?Sized>(value: &T) -> bool {
    value.is_array()
}

#[must_use]
pub fn __ts_aot_array_is_array_false() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::{
        __ts_aot_array_index_or_absent, __ts_aot_array_integer_element, __ts_aot_array_read,
        __ts_aot_unsigned_difference, MAX_ARRAY_INDEX_EXCLUSIVE,
    };

    #[test]
    fn a_non_canonical_float_index_maps_to_the_absent_index() {
        for index in [
            1.5,
            -1.0,
            -0.5,
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            1e10,
            MAX_ARRAY_INDEX_EXCLUSIVE,
        ] {
            assert_eq!(
                __ts_aot_array_index_or_absent(index),
                -1,
                "index {index} is not a canonical array index"
            );
        }
    }

    #[test]
    fn a_canonical_float_index_maps_to_its_integer() {
        assert_eq!(__ts_aot_array_index_or_absent(0.0), 0);
        assert_eq!(__ts_aot_array_index_or_absent(-0.0), 0);
        assert_eq!(__ts_aot_array_index_or_absent(1.0), 1);
        assert_eq!(__ts_aot_array_index_or_absent(2.0), 2);
        assert_eq!(
            __ts_aot_array_index_or_absent(4_294_967_294.0),
            4_294_967_294
        );
    }

    #[test]
    fn a_negative_zero_throws_a_range_error_in_every_integer_element_type() {
        fn assert_negative_zero_throws<T: super::ArrayIntegerElement + core::fmt::Debug>() {
            let previous = std::panic::take_hook();
            std::panic::set_hook(Box::new(|_| {}));
            let result = std::panic::catch_unwind(|| __ts_aot_array_integer_element::<T>(-0.0));
            std::panic::set_hook(previous);
            let payload = result.expect_err("storing -0 in an integer element must throw");
            let message = payload
                .downcast_ref::<String>()
                .expect("the thrown RangeError payload is a String");
            assert!(
                message.starts_with("RangeError:") && message.contains("-0"),
                "the throw must be a RangeError naming -0, got {message}"
            );
        }
        assert_negative_zero_throws::<i8>();
        assert_negative_zero_throws::<i16>();
        assert_negative_zero_throws::<i32>();
        assert_negative_zero_throws::<i64>();
        assert_negative_zero_throws::<u8>();
        assert_negative_zero_throws::<u16>();
        assert_negative_zero_throws::<u32>();
        assert_negative_zero_throws::<u64>();
    }

    #[test]
    fn an_in_range_array_read_returns_the_element() {
        let arr = [10_i64, 20, 30];
        assert_eq!(__ts_aot_array_read(&arr, 0), 10);
        assert_eq!(__ts_aot_array_read(&arr, 2), 30);
    }

    #[test]
    fn an_out_of_range_array_read_throws_a_range_error_naming_the_index_and_length() {
        let arr = [10_i64, 20, 30];
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(|_| {}));
        let result = std::panic::catch_unwind(|| __ts_aot_array_read(&arr, 5));
        std::panic::set_hook(previous);
        let payload = result.expect_err("an out-of-range array read must throw");
        let message = payload
            .downcast_ref::<String>()
            .expect("the thrown RangeError payload is a String");
        assert!(
            message
                .starts_with("RangeError: the AOT array cannot read index 5 while its length is 3"),
            "the throw must name the index and the length, got {message}"
        );
    }

    #[test]
    fn an_unsigned_difference_that_would_go_negative_throws_a_range_error() {
        assert_eq!(__ts_aot_unsigned_difference::<u64, u128>(5, 3), 2);
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(|_| {}));
        let result = std::panic::catch_unwind(|| __ts_aot_unsigned_difference::<u64, u128>(3, 5));
        std::panic::set_hook(previous);
        let payload = result.expect_err("an unsigned underflow must throw");
        let message = payload
            .downcast_ref::<String>()
            .expect("the thrown RangeError payload is a String");
        assert!(
            message.starts_with("RangeError:"),
            "the throw must be a RangeError, got {message}"
        );
    }
}
