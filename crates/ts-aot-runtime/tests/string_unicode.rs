use indexmap::IndexMap;
use ts_aot_runtime::{
    __ts_aot_string_char_code_at, __ts_aot_string_code_point_at, __ts_aot_string_concat,
    __ts_aot_string_normalize, __ts_aot_string_slice_utf16, __ts_aot_string_to_locale_lower_case,
    __ts_aot_string_to_locale_upper_case, __ts_aot_string_to_lower_case,
    __ts_aot_string_to_upper_case, Ctx, Host, JsString, run_in_arena,
};

fn with_ctx<R>(f: impl for<'a> FnOnce(&Ctx<'a>) -> R) -> R {
    struct H;
    impl Host for H {}
    run_in_arena(&H, f)
}

#[test]
fn normalize_forms_match_unicode_normalization() {
    let composed = JsString::from("e\u{301}");
    let decomposed = JsString::from("\u{e9}");
    let ligature = JsString::from("\u{fb01}");
    assert_eq!(
        __ts_aot_string_normalize(&composed, &JsString::from("NFC")).to_std_string_lossy(),
        "\u{e9}"
    );
    assert_eq!(
        __ts_aot_string_normalize(&decomposed, &JsString::from("NFD")).to_std_string_lossy(),
        "e\u{301}"
    );
    assert_eq!(
        __ts_aot_string_normalize(&ligature, &JsString::from("NFKC")).to_std_string_lossy(),
        "fi"
    );
    assert_eq!(
        __ts_aot_string_normalize(&ligature, &JsString::from("NFKD")).to_std_string_lossy(),
        "fi"
    );
}

#[test]
fn normalize_preserves_lone_surrogates() {
    let lone = JsString::from(&[0xD800][..]);
    let normalized = __ts_aot_string_normalize(&lone, &JsString::from("NFC"));
    assert_eq!(normalized.to_vec(), vec![0xD800]);
}

#[test]
#[should_panic(
    expected = "RangeError: The normalization form should be one of NFC, NFD, NFKC, NFKD."
)]
fn normalize_rejects_unknown_form() {
    let _ = __ts_aot_string_normalize(&JsString::from("abc"), &JsString::from("BAD"));
}

#[test]
fn case_mapping_uses_root_locale_semantics() {
    assert_eq!(
        __ts_aot_string_to_upper_case(&JsString::from("abc")).to_std_string_lossy(),
        "ABC"
    );
    assert_eq!(
        __ts_aot_string_to_upper_case(&JsString::from("\u{df}")).to_std_string_lossy(),
        "SS"
    );
    assert_eq!(
        __ts_aot_string_to_lower_case(&JsString::from("\u{130}")).to_std_string_lossy(),
        "i\u{307}"
    );
    assert_eq!(
        __ts_aot_string_to_lower_case(&JsString::from("\u{1e9e}")).to_std_string_lossy(),
        "\u{df}"
    );
}

#[test]
fn locale_case_mapping_uses_turkish_rules() {
    assert_eq!(
        __ts_aot_string_to_locale_upper_case(&JsString::from("i"), &JsString::from("tr"))
            .to_std_string_lossy(),
        "\u{130}"
    );
    assert_eq!(
        __ts_aot_string_to_locale_lower_case(&JsString::from("I"), &JsString::from("tr"))
            .to_std_string_lossy(),
        "\u{131}"
    );
    assert_eq!(
        __ts_aot_string_to_locale_upper_case(&JsString::from("i"), &JsString::from("invalid"))
            .to_std_string_lossy(),
        "I"
    );
}

#[test]
#[should_panic(expected = "RangeError: Invalid language tag")]
fn locale_case_mapping_rejects_invalid_tag() {
    let _ = __ts_aot_string_to_locale_upper_case(&JsString::from("i"), &JsString::from("en_US"));
}

#[test]
fn locale_validation_rejects_node_invalid_tags_with_node_messages() {
    for (tag, expected) in [
        ("en-a", "RangeError: Invalid language tag: en-a"),
        ("en-US-u", "RangeError: Invalid language tag: en-us-u"),
        ("en-US-US", "RangeError: Invalid language tag: en-US-US"),
        ("en_US", "RangeError: Invalid language tag: en_US"),
        ("abcd", "RangeError: Invalid language tag: abcd"),
        ("EN-US-A", "RangeError: Invalid language tag: en-us-a"),
        (
            "en-Latn-Latn",
            "RangeError: Invalid language tag: en-Latn-Latn",
        ),
        (
            "en-u-ca-gregory-u-nu",
            "RangeError: Invalid language tag: en-u-ca-gregory-u-nu",
        ),
        (
            "abcdef-abcde-ABCDE",
            "RangeError: Invalid language tag: abcdef-abcde-abcde",
        ),
        (
            "en-abcde-ABCDE",
            "RangeError: Invalid language tag: en-abcde-abcde",
        ),
    ] {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ =
                __ts_aot_string_to_locale_upper_case(&JsString::from("i"), &JsString::from(tag));
        }));
        let payload = result.expect_err("invalid language tag must throw");
        let message = payload
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| {
                payload
                    .downcast_ref::<&str>()
                    .map(|text| (*text).to_owned())
            })
            .expect("the thrown value must be a string");
        assert_eq!(message, expected, "tag {tag}");
    }
}

#[test]
fn locale_validation_accepts_structural_tags_node_accepts() {
    for tag in [
        "invalid",
        "en",
        "en-US",
        "en-abcde",
        "en-Latn-US",
        "en-u-ca-gregory",
        "en-x-foo",
        "en-a-foo",
        "abcde",
    ] {
        assert_eq!(
            __ts_aot_string_to_locale_upper_case(&JsString::from("i"), &JsString::from(tag))
                .to_std_string_lossy(),
            "I",
            "tag {tag}"
        );
    }
}

#[test]
fn char_code_and_code_point_use_utf16_units() {
    let text = JsString::from("a\u{1F600}b");
    assert_eq!(__ts_aot_string_char_code_at(&text, 1), f64::from(0xD83D));
    assert_eq!(__ts_aot_string_char_code_at(&text, 2), f64::from(0xDE00));
    assert_eq!(
        __ts_aot_string_code_point_at(&text, 1),
        Some(f64::from(0x1F600))
    );
    assert_eq!(
        __ts_aot_string_code_point_at(&text, 2),
        Some(f64::from(0xDE00))
    );
    assert!(__ts_aot_string_char_code_at(&text, 4).is_nan());
    assert!(__ts_aot_string_code_point_at(&text, 4).is_none());
    assert!(__ts_aot_string_code_point_at(&text, -1).is_none());
}

#[test]
fn slice_supports_negative_and_default_bounds() {
    let text = JsString::from("a\u{1F600}b");
    let head =
        with_ctx(|ctx| __ts_aot_string_slice_utf16(ctx, &text, 1, i64::MAX).to_std_string_lossy());
    assert_eq!(head, "\u{1F600}b");
    let ctx_result =
        with_ctx(|ctx| __ts_aot_string_slice_utf16(ctx, &text, 1, 3).to_std_string_lossy());
    assert_eq!(ctx_result, "\u{1F600}");
    let negative =
        with_ctx(|ctx| __ts_aot_string_slice_utf16(ctx, &text, -3, -1).to_std_string_lossy());
    assert_eq!(negative, "\u{1F600}");
    let empty = with_ctx(|ctx| __ts_aot_string_slice_utf16(ctx, &text, 3, 1).to_std_string_lossy());
    assert_eq!(empty, "");
}

#[test]
fn concatenated_string_hashes_and_compares_as_its_content() {
    with_ctx(|ctx| {
        let left = JsString::from("a");
        let right = JsString::from("b");
        let combined = __ts_aot_string_concat(ctx, &left, &right);
        let mut map: IndexMap<JsString, JsString> = IndexMap::new();
        map.insert(combined.clone(), JsString::from("hit"));
        assert_eq!(
            map.get(&JsString::from("ab"))
                .map(JsString::to_std_string_lossy),
            Some("hit".to_owned())
        );
        assert_eq!(combined, JsString::from("ab"));
    });
}
