use ts_aot_runtime::{
    __ts_aot_array_has_key, __ts_aot_array_set, __ts_aot_array_truncate,
    __ts_aot_string_char_at_optional, Ctx, Host, JsString, MAX_DENSE_ARRAY_LEN, run_in_arena,
};

fn with_ctx<R>(f: impl for<'a> FnOnce(&Ctx<'a>) -> R) -> R {
    struct H;
    impl Host for H {}
    run_in_arena(&H, f)
}

fn key(text: &str) -> JsString<'_> {
    JsString::Valid(text)
}

#[test]
fn has_key_finds_array_prototype_members() {
    let present = [
        "push",
        "length",
        "map",
        "at",
        "join",
        "toString",
        "__proto__",
    ];
    for name in present {
        assert!(
            __ts_aot_array_has_key(&[1_i64, 2, 3], &key(name)),
            "`{name} in [1, 2, 3]` is true in JavaScript because the array prototype provides it"
        );
    }
}

#[test]
fn has_key_still_separates_present_indices_from_absent_ones() {
    let arr = [1_i64, 2, 3];
    assert!(__ts_aot_array_has_key(&arr, &key("0")));
    assert!(__ts_aot_array_has_key(&arr, &key("2")));
    assert!(!__ts_aot_array_has_key(&arr, &key("3")));
    assert!(!__ts_aot_array_has_key(&arr, &key("-1")));
    assert!(!__ts_aot_array_has_key(&arr, &key("1.5")));
    assert!(!__ts_aot_array_has_key(&arr, &key("nope")));
}

#[test]
fn appending_below_the_dense_cap_still_succeeds() {
    let mut arr = vec![1_i64, 2];
    assert!(__ts_aot_array_set(&mut arr, 2, 3));
    assert_eq!(arr, vec![1, 2, 3]);
    assert!(__ts_aot_array_set(&mut arr, 0, 9));
    assert_eq!(arr, vec![9, 2, 3]);
}

#[test]
fn appending_at_the_dense_cap_throws() {
    let cap = usize::try_from(MAX_DENSE_ARRAY_LEN).expect("the dense cap fits a usize");
    let mut arr = vec![(); cap - 1];
    let index = i64::from(MAX_DENSE_ARRAY_LEN) - 1;
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = __ts_aot_array_set(&mut arr, index, ());
    }));
    assert!(
        result.is_err(),
        "index {index} would make the length {cap}, which is past the dense cap, so the write \
         must throw instead of growing the array"
    );
}

#[test]
fn truncating_a_full_array_to_its_own_length_does_not_grow() {
    let cap = usize::try_from(MAX_DENSE_ARRAY_LEN).expect("the dense cap fits a usize");
    let mut arr = vec![(); cap];
    let len = __ts_aot_array_truncate(&mut arr, f64::from(MAX_DENSE_ARRAY_LEN));
    assert_eq!(len, f64::from(MAX_DENSE_ARRAY_LEN));
    assert_eq!(arr.len(), cap);
}

#[test]
fn truncating_shrinks_and_extends_to_the_previous_length() {
    let mut arr = vec![1_i64, 2, 3, 4];
    assert_eq!(__ts_aot_array_truncate(&mut arr, 2.0), 2.0);
    assert_eq!(arr, vec![1, 2]);
    assert_eq!(__ts_aot_array_truncate(&mut arr, 2.0), 2.0);
    assert_eq!(arr, vec![1, 2]);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = __ts_aot_array_truncate(&mut arr, 3.0);
    }));
    assert!(
        result.is_err(),
        "growing an AOT array would create holes, so it must throw"
    );
}

#[test]
fn char_at_optional_keeps_a_lone_surrogate_unit() {
    let lone = [0xD800_u16];
    let out = with_ctx(|ctx| {
        let s = JsString::Raw(&lone);
        __ts_aot_string_char_at_optional(ctx, &s, 0.0).map(|c| match c {
            JsString::Raw(units) => units.to_vec(),
            JsString::Valid(text) => text.encode_utf16().collect(),
        })
    });
    assert_eq!(
        out,
        Some(vec![0xD800]),
        "`\"\\uD800\".charAt(0)` keeps the lone surrogate code unit"
    );
}

#[test]
fn char_at_optional_reads_units_of_a_paired_surrogate() {
    let pair = [0xD83D_u16, 0xDE00];
    let out = with_ctx(|ctx| {
        let s = JsString::Raw(&pair);
        let first = __ts_aot_string_char_at_optional(ctx, &s, 0.0).map(|c| match c {
            JsString::Raw(units) => units.to_vec(),
            JsString::Valid(text) => text.encode_utf16().collect(),
        });
        let second = __ts_aot_string_char_at_optional(ctx, &s, 1.0).map(|c| match c {
            JsString::Raw(units) => units.to_vec(),
            JsString::Valid(text) => text.encode_utf16().collect(),
        });
        let missing = __ts_aot_string_char_at_optional(ctx, &s, 2.0).is_none();
        let fractional = __ts_aot_string_char_at_optional(ctx, &s, 0.5).is_none();
        (first, second, missing, fractional)
    });
    assert_eq!(out, (Some(vec![0xD83D]), Some(vec![0xDE00]), true, true));
}

#[test]
fn char_at_optional_reads_a_valid_string() {
    let out = with_ctx(|ctx| {
        let s = JsString::Valid("ab");
        let first = __ts_aot_string_char_at_optional(ctx, &s, 0.0).map(|c| c.to_string_lossy());
        let missing = __ts_aot_string_char_at_optional(ctx, &s, 2.0).is_none();
        let negative = __ts_aot_string_char_at_optional(ctx, &s, -1.0).is_none();
        (first, missing, negative)
    });
    assert_eq!(out, (Some("a".to_owned()), true, true));
}
