use std::cell::{Ref, RefCell};
use std::fmt;

use bumpalo::collections::Vec as BumpVec;

use crate::arena::Ctx;
use crate::array::{
    __ts_aot_array_concat, __ts_aot_array_create_with_len, __ts_aot_array_from,
    __ts_aot_array_from_length_mapped, __ts_aot_array_from_mapped, __ts_aot_array_from_string,
    __ts_aot_array_get, __ts_aot_array_get_or_default, __ts_aot_array_has_index,
    __ts_aot_array_has_key, __ts_aot_array_hole, __ts_aot_array_len, __ts_aot_array_own_keys,
    __ts_aot_array_push, __ts_aot_array_read, __ts_aot_array_set, __ts_aot_array_truncate,
    ArrayLen, ArraySetLen, ArrayView, IsArray,
};
use crate::string::JsString;

pub struct Array<'a, T> {
    cell: &'a RefCell<BumpVec<'a, T>>,
    identity: &'a (),
}

impl<T> Clone for Array<'_, T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for Array<'_, T> {}

impl<T> PartialEq for Array<'_, T> {
    fn eq(&self, other: &Self) -> bool {
        self.ptr_eq(*other)
    }
}

impl<T: fmt::Debug> fmt::Debug for Array<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.cell.borrow().iter()).finish()
    }
}

impl<T> ArrayLen for Array<'_, T> {
    fn view_len(&self) -> usize {
        self.cell.borrow().len()
    }
}

impl<T: Clone> ArrayView for Array<'_, T> {
    type Item = T;

    fn view_get(&self, index: usize) -> Option<T> {
        self.cell.borrow().get(index).cloned()
    }
}

fn slice_bound(index: i64, len: i64) -> i64 {
    if index < 0 {
        len.saturating_add(index).max(0)
    } else {
        index.min(len)
    }
}

impl<'a, T> Array<'a, T> {
    #[must_use]
    pub fn new(ctx: &Ctx<'a>, elements: BumpVec<'a, T>) -> Self {
        let identity: &'a () = ctx.arena.alloc(());
        Self {
            cell: ctx.arena.alloc(RefCell::new(elements)),
            identity,
        }
    }

    #[must_use]
    pub fn identity(&self) -> *const () {
        std::ptr::from_ref(self.identity).cast::<()>()
    }

    #[must_use]
    pub fn contents(&self) -> Ref<'_, BumpVec<'a, T>> {
        self.cell.borrow()
    }

    #[must_use]
    pub fn from_slice(ctx: &Ctx<'a>, elements: &[T]) -> Self
    where
        T: Clone,
    {
        __ts_aot_array_from(ctx, elements)
    }

    #[must_use]
    pub fn copy_contents(&self, ctx: &Ctx<'a>) -> Self
    where
        T: Clone,
    {
        let elements = {
            let source = self.cell.borrow();
            BumpVec::from_iter_in(source.iter().cloned(), ctx.arena)
        };
        Self {
            cell: ctx.arena.alloc(RefCell::new(elements)),
            identity: self.identity,
        }
    }

    #[must_use]
    pub fn hole(ctx: &Ctx<'a>) -> Self
    where
        T: Default,
    {
        __ts_aot_array_hole(ctx)
    }

    #[must_use]
    pub fn with_len(ctx: &Ctx<'a>, len: i64) -> Self
    where
        T: Default + Clone,
    {
        __ts_aot_array_create_with_len(ctx, len)
    }

    #[must_use]
    pub fn concat(ctx: &Ctx<'a>, parts: impl IntoIterator<Item = Self>) -> Self
    where
        T: Clone,
    {
        let mut chunks = BumpVec::new_in(ctx.arena);
        for part in parts {
            chunks.push(part);
        }
        __ts_aot_array_concat(ctx, chunks)
    }

    #[must_use]
    pub fn ptr_eq(&self, other: Self) -> bool {
        std::ptr::eq(self.cell, other.cell)
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.cell.borrow().len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.cell.borrow().is_empty()
    }

    #[must_use]
    pub fn length(&self) -> f64 {
        __ts_aot_array_len(self)
    }

    #[must_use]
    pub fn get(&self, index: i64) -> Option<T>
    where
        T: Clone,
    {
        __ts_aot_array_get(self, index)
    }

    #[must_use]
    pub fn read(&self, index: i64) -> T
    where
        T: Clone,
    {
        __ts_aot_array_read(self, index)
    }

    #[must_use]
    pub fn get_or_default(&self, index: i64) -> T
    where
        T: Clone + Default,
    {
        __ts_aot_array_get_or_default(self, index)
    }

    #[must_use]
    pub fn set(&self, index: i64, value: T) -> bool {
        let mut handle = *self;
        __ts_aot_array_set(&mut handle, index, value)
    }

    #[must_use]
    pub fn push(&self, item: T) -> i64
    where
        T: Clone,
    {
        let mut handle = *self;
        __ts_aot_array_push(&mut handle, item)
    }

    #[must_use]
    pub fn pop(&self) -> Option<T> {
        self.cell.borrow_mut().pop()
    }

    #[must_use]
    pub fn has_index(&self, index: i64) -> bool {
        __ts_aot_array_has_index(self, index)
    }

    #[must_use]
    pub fn has_key(&self, key: &JsString) -> bool {
        __ts_aot_array_has_key(self, key)
    }

    #[must_use]
    pub fn truncate(&self, len: f64) -> f64 {
        let mut handle = *self;
        __ts_aot_array_truncate(&mut handle, len)
    }

    #[must_use]
    pub fn own_keys(&self, ctx: &Ctx<'a>, include_length: bool) -> Array<'a, JsString> {
        __ts_aot_array_own_keys(ctx, self, include_length)
    }

    #[must_use]
    pub fn slice(&self, ctx: &Ctx<'a>, start: i64, end: Option<i64>) -> Self
    where
        T: Clone,
    {
        let elements = {
            let source = self.cell.borrow();
            let len = i64::try_from(source.len()).unwrap_or(i64::MAX);
            let from = usize::try_from(slice_bound(start, len)).unwrap_or(0);
            let to = usize::try_from(slice_bound(end.unwrap_or(len), len)).unwrap_or(0);
            if from < to {
                BumpVec::from_iter_in(source[from..to].iter().cloned(), ctx.arena)
            } else {
                BumpVec::new_in(ctx.arena)
            }
        };
        Self::new(ctx, elements)
    }

    #[must_use]
    pub fn index_of(&self, needle: &T) -> f64
    where
        T: PartialEq,
    {
        match self.cell.borrow().iter().position(|item| item == needle) {
            Some(index) => f64::from(u32::try_from(index).unwrap_or(u32::MAX)),
            None => -1.0,
        }
    }

    #[must_use]
    pub fn join_with<F>(&self, _ctx: &Ctx<'a>, separator: &str, mut format: F) -> JsString
    where
        F: FnMut(&T) -> String,
    {
        let text = {
            let source = self.cell.borrow();
            let parts: Vec<String> = source.iter().map(&mut format).collect();
            parts.join(separator)
        };
        JsString::from(text)
    }

    #[must_use]
    pub fn push_index(&self, index: i64) -> i64
    where
        T: Clone,
    {
        let value = self.read(index);
        self.push(value)
    }

    #[must_use]
    pub fn set_from(&self, destination: i64, source: i64) -> bool
    where
        T: Clone,
    {
        let value = self.read(source);
        self.set(destination, value)
    }

    #[must_use]
    pub fn set_index_read<F>(&self, index_source: i64, to_index: F, value: T) -> bool
    where
        T: Clone,
        F: FnOnce(T) -> i64,
    {
        let index = to_index(self.read(index_source));
        self.set(index, value)
    }
}

impl<'a> Array<'a, JsString> {
    #[must_use]
    pub fn from_string(ctx: &Ctx<'a>, text: &JsString) -> Self {
        __ts_aot_array_from_string(ctx, text)
    }
}

impl<'a, R> Array<'a, R> {
    #[must_use]
    pub fn from_mapped<T, F>(ctx: &Ctx<'a>, elements: &[T], mapfn: F) -> Self
    where
        T: Clone,
        F: FnMut(T, i64) -> R,
    {
        __ts_aot_array_from_mapped(ctx, elements, mapfn)
    }

    #[must_use]
    pub fn from_length_mapped<T, F>(ctx: &Ctx<'a>, len: i64, mapfn: F) -> Self
    where
        T: Default,
        F: FnMut(T, i64) -> R,
    {
        __ts_aot_array_from_length_mapped(ctx, len, mapfn)
    }
}

#[must_use]
pub fn __ts_aot_array_copy<'a, T: Clone>(ctx: &Ctx<'a>, source: &Array<'a, T>) -> Array<'a, T> {
    source.copy_contents(ctx)
}

impl<T> ArraySetLen for Array<'_, T> {
    type Item = T;

    fn current_len(&self) -> usize {
        self.cell.borrow().len()
    }

    fn truncate_to(&mut self, len: usize) {
        self.cell.borrow_mut().truncate(len);
    }

    fn push_item(&mut self, value: T) {
        self.cell.borrow_mut().push(value);
    }

    fn set_item(&mut self, idx: usize, value: T) {
        self.cell.borrow_mut()[idx] = value;
    }
}

impl<T> IsArray for Array<'_, T> {
    fn is_array(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::Array;
    use crate::arena::{Ctx, Host, run_in_arena};
    use crate::array::{
        __ts_aot_array_is_array, __ts_aot_array_len, __ts_aot_array_set, __ts_aot_array_truncate,
    };
    use crate::string::JsString;

    struct NoHost;

    impl Host for NoHost {}

    fn without_panic_hook<R>(body: impl FnOnce() -> R) -> std::thread::Result<R> {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(|_| {}));
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(body));
        std::panic::set_hook(previous);
        result
    }

    #[test]
    fn copying_a_handle_shares_the_same_array() {
        let host = NoHost;
        run_in_arena(&host, |ctx: &Ctx| {
            let a = Array::from_slice(ctx, &[1_i64, 2, 3]);
            let b = a;
            assert!(a.ptr_eq(b));
            assert!(a.set(0, 9));
            assert_eq!(b.get(0), Some(9));
            assert_eq!(a.read(0), 9);
            assert_eq!(b.len(), 3);
        });
    }

    #[test]
    fn two_arrays_with_equal_contents_are_distinct_handles() {
        let host = NoHost;
        run_in_arena(&host, |ctx: &Ctx| {
            let a = Array::from_slice(ctx, &[1_i64, 2, 3]);
            let b = Array::from_slice(ctx, &[1_i64, 2, 3]);
            assert!(!a.ptr_eq(b));
            assert!(a.set(0, 9));
            assert_eq!(b.get(0), Some(1));
        });
    }

    #[test]
    fn the_handle_reports_the_javascript_length() {
        let host = NoHost;
        run_in_arena(&host, |ctx: &Ctx| {
            let a = Array::from_slice(ctx, &[1_i64, 2, 3]);
            assert_eq!(a.length(), 3.0);
            assert_eq!(a.len(), 3);
            assert!(!a.is_empty());
            let sized = Array::<i64>::with_len(ctx, 2);
            assert_eq!(sized.length(), 2.0);
            assert_eq!(sized.read(0), 0);
        });
    }

    #[test]
    fn the_existing_array_helpers_accept_the_handle_unchanged() {
        let host = NoHost;
        run_in_arena(&host, |ctx: &Ctx| {
            let mut handle = Array::from_slice(ctx, &[1_i64, 2, 3]);
            assert!(__ts_aot_array_set(&mut handle, 1, 20));
            assert_eq!(handle.read(1), 20);
            assert_eq!(__ts_aot_array_len(&*handle.cell.borrow()), 3.0);
            assert!(__ts_aot_array_is_array(&handle));
            assert_eq!(__ts_aot_array_truncate(&mut handle, 2.0), 2.0);
            assert_eq!(handle.len(), 2);
        });
    }

    #[test]
    fn pushing_an_element_read_from_the_same_array_does_not_double_borrow() {
        let host = NoHost;
        run_in_arena(&host, |ctx: &Ctx| {
            let a = Array::from_slice(ctx, &[7_i64, 8, 9]);
            let len = a.push_index(0);
            assert_eq!(len, 4);
            assert_eq!(a.read(3), 7);
        });
    }

    #[test]
    fn assigning_an_element_read_from_the_same_array_does_not_double_borrow() {
        let host = NoHost;
        run_in_arena(&host, |ctx: &Ctx| {
            let a = Array::from_slice(ctx, &[7_i64, 8, 9]);
            assert!(a.set_from(1, 0));
            assert_eq!(a.read(1), 7);
            assert_eq!(a.read(0), 7);
        });
    }

    #[test]
    fn assigning_at_an_index_read_from_the_same_array_does_not_double_borrow() {
        let host = NoHost;
        run_in_arena(&host, |ctx: &Ctx| {
            let a = Array::from_slice(ctx, &[1_i64, 5, 3]);
            assert!(a.set_index_read(0, |value| value, 9));
            assert_eq!(a.read(1), 9);
            assert_eq!(a.read(0), 1);
        });
    }

    #[test]
    fn a_read_used_as_a_write_argument_does_not_double_borrow() {
        let host = NoHost;
        run_in_arena(&host, |ctx: &Ctx| {
            let a = Array::from_slice(ctx, &[1_i64, 2, 3]);
            let value = a.get(1).expect("index 1 is present");
            assert!(a.set(0, value));
            let pushed = a.push(a.get(0).expect("index 0 is present"));
            assert_eq!(pushed, 4);
            assert_eq!(a.read(0), 2);
            assert_eq!(a.read(3), 2);
        });
    }

    #[test]
    fn a_naive_nested_borrow_of_the_same_cell_would_panic() {
        let host = NoHost;
        run_in_arena(&host, |ctx: &Ctx| {
            let a = Array::from_slice(ctx, &[1_i64, 2, 3]);
            let result = without_panic_hook(|| {
                let cell = a.cell;
                let read = cell.borrow();
                let write = cell.borrow_mut();
                drop((read, write));
            });
            assert!(
                result.is_err(),
                "a nested borrow_mut under a live borrow must panic, which is why every read \
                 returns an owned value instead of a borrow guard"
            );
        });
    }

    #[test]
    fn extending_a_handle_through_truncate_still_throws_a_range_error() {
        let host = NoHost;
        run_in_arena(&host, |ctx: &Ctx| {
            let a = Array::from_slice(ctx, &[1_i64, 2, 3]);
            let result = without_panic_hook(|| a.truncate(5.0));
            let payload = result.expect_err("extending a dense handle must throw");
            let message = payload
                .downcast_ref::<String>()
                .expect("the thrown RangeError payload is a String");
            assert!(
                message.starts_with("RangeError: the AOT array cannot extend to length 5"),
                "the throw must match the existing helper, got {message}"
            );
        });
    }

    #[test]
    fn slice_index_of_and_pop_mirror_the_javascript_operations() {
        let host = NoHost;
        run_in_arena(&host, |ctx: &Ctx| {
            let a = Array::from_slice(ctx, &[10_i64, 20, 30, 20]);
            let middle = a.slice(ctx, 1, Some(3));
            assert_eq!(middle.len(), 2);
            assert_eq!(middle.read(0), 20);
            assert_eq!(a.index_of(&20), 1.0);
            assert_eq!(a.index_of(&99), -1.0);
            assert_eq!(a.pop(), Some(20));
            assert_eq!(a.len(), 3);
            let negative = a.slice(ctx, -2, None);
            assert_eq!(negative.len(), 2);
            assert_eq!(negative.read(0), 20);
            assert_eq!(negative.read(1), 30);
            assert!(a.slice(ctx, 2, Some(1)).is_empty());
        });
    }

    #[test]
    fn has_index_and_has_key_mirror_the_helpers() {
        let host = NoHost;
        run_in_arena(&host, |ctx: &Ctx| {
            let a = Array::from_slice(ctx, &[1_i64, 2, 3]);
            assert!(a.has_index(2));
            assert!(!a.has_index(3));
            assert!(!a.has_index(-1));
            assert!(a.has_key(&JsString::from("length")));
            assert!(a.has_key(&JsString::from("1")));
            assert!(!a.has_key(&JsString::from("3")));
            assert!(!a.has_key(&JsString::from("name")));
        });
    }

    #[test]
    fn the_constructors_mirror_the_array_helpers() {
        let host = NoHost;
        run_in_arena(&host, |ctx: &Ctx| {
            let mapped =
                Array::<i64>::from_mapped(ctx, &[1_i64, 2], |value, index| value * 10 + index);
            assert_eq!(mapped.len(), 2);
            assert_eq!(mapped.read(1), 21);
            let length_mapped = Array::<i64>::from_length_mapped(ctx, 2, |_: i64, index| index);
            assert_eq!(length_mapped.read(1), 1);
            let concatenated = Array::concat(ctx, [mapped, length_mapped]);
            assert_eq!(concatenated.len(), 4);
            assert_eq!(concatenated.read(3), 1);
            assert_eq!(concatenated.own_keys(ctx, true).len(), 5);
            let hole = Array::<i64>::hole(ctx);
            assert_eq!(hole.len(), 1);
            let from_string: Array<'_, JsString> = Array::from_string(ctx, &JsString::from("ab"));
            assert_eq!(from_string.len(), 2);
            assert_eq!(from_string.read(0), JsString::from("a"));
        });
    }

    #[test]
    fn join_with_uses_the_supplied_formatter() {
        let host = NoHost;
        run_in_arena(&host, |ctx: &Ctx| {
            let a = Array::from_slice(ctx, &[1_i64, 2, 3]);
            let joined = a.join_with(ctx, "-", ToString::to_string);
            assert_eq!(joined, JsString::from("1-2-3"));
            let empty = Array::<i64>::hole(ctx);
            assert_eq!(empty.get_or_default(5), 0);
        });
    }
}
