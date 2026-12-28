pub use ts_aot_core::MAX_DENSE_ARRAY_LEN;

mod arena;
mod array;
mod array_buffer;
mod array_handle;
mod bigint;
mod caught;
mod date;
mod generator;
mod host;
mod json;
mod map;
mod math;
mod module;
mod numbers;
mod object;
mod promise;
mod regex;
mod result;
mod string;
mod symbol;
mod type_of;
mod typed_array;
mod unicode;
mod weakmap;
mod weakref;
mod weakset;

pub use arena::{Ctx, Host, run_in_arena};
pub use array::{
    __ts_aot_array_concat, __ts_aot_array_create, __ts_aot_array_create_with_len,
    __ts_aot_array_from, __ts_aot_array_from_length_mapped, __ts_aot_array_from_mapped,
    __ts_aot_array_from_string, __ts_aot_array_get, __ts_aot_array_get_or_default,
    __ts_aot_array_has_index, __ts_aot_array_has_key, __ts_aot_array_hole, __ts_aot_array_index,
    __ts_aot_array_index_of, __ts_aot_array_index_or_absent, __ts_aot_array_integer_element,
    __ts_aot_array_integer_element_from, __ts_aot_array_is_array, __ts_aot_array_is_array_false,
    __ts_aot_array_len, __ts_aot_array_own_keys, __ts_aot_array_push, __ts_aot_array_read,
    __ts_aot_array_set, __ts_aot_array_truncate, __ts_aot_unsigned_difference, ArrayLen,
    ArraySetLen, ArrayView, IsArray, MAX_ARRAY_INDEX_EXCLUSIVE, TsArrayMarker,
};
pub use array_buffer::{__ts_aot_array_buffer_new, __ts_aot_array_buffer_slice, ArrayBufferHandle};
pub use array_handle::{__ts_aot_array_copy, Array};
pub use bigint::{
    __ts_aot_bigint_add, __ts_aot_bigint_and, __ts_aot_bigint_as_int_n, __ts_aot_bigint_as_uint_n,
    __ts_aot_bigint_div, __ts_aot_bigint_eq, __ts_aot_bigint_from_number, __ts_aot_bigint_ge,
    __ts_aot_bigint_gt, __ts_aot_bigint_invalid_bits, __ts_aot_bigint_le, __ts_aot_bigint_lt,
    __ts_aot_bigint_mul, __ts_aot_bigint_neg, __ts_aot_bigint_neq, __ts_aot_bigint_new,
    __ts_aot_bigint_not, __ts_aot_bigint_or, __ts_aot_bigint_pow, __ts_aot_bigint_rem,
    __ts_aot_bigint_shl, __ts_aot_bigint_shr, __ts_aot_bigint_sub, __ts_aot_bigint_to_number,
    __ts_aot_bigint_to_string, __ts_aot_bigint_xor, BigIntHandle, BigIntSyntaxError, f64_to_bigint,
    parse_string_integer_literal,
};
pub use bumpalo;
pub use bumpalo::Bump;
pub use caught::{
    __ts_aot_catch_bind, __ts_aot_catch_refuse, __ts_aot_catch_string, __ts_aot_catch_typed,
    __ts_aot_caught_eq, __ts_aot_caught_eq_dyn, __ts_aot_caught_number, __ts_aot_caught_string,
    __ts_aot_caught_to, __ts_aot_string_to_number, CaughtValue, FromCaught,
};
pub use date::{
    __ts_aot_date_get_date, __ts_aot_date_get_full_year, __ts_aot_date_get_hours,
    __ts_aot_date_get_milliseconds, __ts_aot_date_get_minutes, __ts_aot_date_get_month,
    __ts_aot_date_get_seconds, __ts_aot_date_get_time, __ts_aot_date_is_invalid,
    __ts_aot_date_new_from_ms, __ts_aot_date_now, __ts_aot_date_parse, __ts_aot_date_to_iso_string,
    __ts_aot_date_value_of, MS_PER_DAY, parse_iso8601_to_ms,
};
pub use generator::{
    __ts_aot_async_generator_new, __ts_aot_generator_new, AsyncGenYield, AsyncGenerator, Generator,
    GeneratorIntoIter, GeneratorRefIntoIter, GeneratorResult,
};
pub use host::{
    __ts_aot_async_generator_rethrow, __ts_aot_async_generator_throw, __ts_aot_host_console_log,
    __ts_aot_throw,
};
pub use json::{
    __ts_aot_json_parse, __ts_aot_json_parse_string, __ts_aot_json_parse_vec_string,
    __ts_aot_json_stringify, __ts_aot_json_stringify_string,
};
pub use map::{__ts_aot_map_create, __ts_aot_map_get, __ts_aot_map_set, __ts_aot_object_keys};
pub use math::{
    __ts_aot_math_abs, __ts_aot_math_acos, __ts_aot_math_acosh, __ts_aot_math_asin,
    __ts_aot_math_asinh, __ts_aot_math_atan, __ts_aot_math_atan2, __ts_aot_math_atanh,
    __ts_aot_math_cbrt, __ts_aot_math_ceil, __ts_aot_math_clz32, __ts_aot_math_cos,
    __ts_aot_math_cosh, __ts_aot_math_exp, __ts_aot_math_expm1, __ts_aot_math_floor,
    __ts_aot_math_fround, __ts_aot_math_hypot, __ts_aot_math_imul, __ts_aot_math_log,
    __ts_aot_math_log1p, __ts_aot_math_log2, __ts_aot_math_log10, __ts_aot_math_max,
    __ts_aot_math_min, __ts_aot_math_pow, __ts_aot_math_random, __ts_aot_math_round,
    __ts_aot_math_sign, __ts_aot_math_sin, __ts_aot_math_sinh, __ts_aot_math_sqrt,
    __ts_aot_math_tan, __ts_aot_math_tanh, __ts_aot_math_trunc,
};
pub use module::{__ts_aot_dynamic_import, __ts_aot_module_register, ModuleNamespace};
pub use numbers::{
    __ts_aot_number_to_exponential, __ts_aot_number_to_fixed, __ts_aot_number_to_precision,
    __ts_aot_number_to_string,
};
pub use object::{__ts_aot_object_is, SameValue};
pub use promise::{
    __ts_aot_await, __ts_aot_await_value, __ts_aot_await_value_gen, __ts_aot_await_value_raw,
    __ts_aot_enqueue_microtask, __ts_aot_promise_all, __ts_aot_promise_all_settled,
    __ts_aot_promise_any, __ts_aot_promise_catch, __ts_aot_promise_catch_value,
    __ts_aot_promise_create, __ts_aot_promise_finally, __ts_aot_promise_finally_value,
    __ts_aot_promise_race, __ts_aot_promise_reject, __ts_aot_promise_reject_value,
    __ts_aot_promise_resolve, __ts_aot_promise_resolve_value, __ts_aot_promise_then,
    __ts_aot_promise_then_value, __ts_aot_run_or_poll, __ts_aot_runtime_run, AggregateError,
    AwaitFuture, Promise, PromiseSettledResult,
};
pub use regex::{__ts_aot_regex_new, RegExpHandle};
pub use result::{__ts_aot_result_err, __ts_aot_result_ok, __ts_aot_result_unwrap_ok};
pub use string::{
    __ts_aot_string_char_at, __ts_aot_string_char_at_optional, __ts_aot_string_char_code_at,
    __ts_aot_string_code_point_at, __ts_aot_string_concat, __ts_aot_string_equals,
    __ts_aot_string_from_char_code, __ts_aot_string_from_code_point, __ts_aot_string_index_of,
    __ts_aot_string_len, __ts_aot_string_slice_utf16, __ts_aot_string_substring_utf16, JsString,
};
pub use symbol::{
    __ts_aot_symbol_for, __ts_aot_symbol_key_for, __ts_aot_symbol_new, __ts_aot_symbol_new_desc,
};
pub use type_of::{
    __ts_aot_op_in, __ts_aot_op_instanceof, __ts_aot_typeof, __ts_aot_typeof_null,
    __ts_aot_typeof_unit, TsClassId,
};
pub use typed_array::{__ts_aot_typed_array_new, TypedArrayHandle, TypedArrayKind};
pub use unicode::{
    __ts_aot_string_normalize, __ts_aot_string_to_locale_lower_case,
    __ts_aot_string_to_locale_upper_case, __ts_aot_string_to_lower_case,
    __ts_aot_string_to_upper_case,
};
pub use weakmap::{
    __ts_aot_weak_map_clear, __ts_aot_weak_map_delete, __ts_aot_weak_map_get,
    __ts_aot_weak_map_has, __ts_aot_weak_map_new, __ts_aot_weak_map_set, WeakMapHandle,
};
pub use weakref::{__ts_aot_weak_ref_deref, __ts_aot_weak_ref_new, WeakRefHandle, WeakRefTarget};
pub use weakset::{
    __ts_aot_weak_set_add, __ts_aot_weak_set_delete, __ts_aot_weak_set_has, __ts_aot_weak_set_new,
    WeakSetHandle, WeakSetKey,
};
