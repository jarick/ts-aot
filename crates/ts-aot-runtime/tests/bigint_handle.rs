use num_bigint::BigInt;
use num_traits::{Signed, Zero};
use ts_aot_runtime::{
    __ts_aot_bigint_add, __ts_aot_bigint_as_int_n, __ts_aot_bigint_as_uint_n, __ts_aot_bigint_div,
    __ts_aot_bigint_eq, __ts_aot_bigint_from_number, __ts_aot_bigint_ge, __ts_aot_bigint_gt,
    __ts_aot_bigint_invalid_bits, __ts_aot_bigint_le, __ts_aot_bigint_lt, __ts_aot_bigint_mul,
    __ts_aot_bigint_neg, __ts_aot_bigint_neq, __ts_aot_bigint_new, __ts_aot_bigint_not,
    __ts_aot_bigint_pow, __ts_aot_bigint_rem, __ts_aot_bigint_shl, __ts_aot_bigint_shr,
    __ts_aot_bigint_sub, __ts_aot_bigint_to_number, __ts_aot_bigint_to_string, __ts_aot_catch_bind,
    BigIntHandle, BigIntSyntaxError, CaughtValue, parse_string_integer_literal,
};

fn b(s: &str) -> BigIntHandle {
    __ts_aot_bigint_new(s)
}

fn bi(s: &str) -> BigInt {
    s.parse::<BigInt>().expect("valid literal")
}

#[test]
fn parse_string_integer_literal_decimal_with_sign() {
    assert_eq!(parse_string_integer_literal("42").unwrap(), bi("42"));
    assert_eq!(parse_string_integer_literal("-42").unwrap(), bi("-42"));
    assert_eq!(parse_string_integer_literal("+42").unwrap(), bi("42"));
}

#[test]
fn parse_string_integer_literal_hex_prefix() {
    assert_eq!(parse_string_integer_literal("0x10").unwrap(), bi("16"));
    assert_eq!(parse_string_integer_literal("0X10").unwrap(), bi("16"));
    assert_eq!(parse_string_integer_literal("0xff").unwrap(), bi("255"));
}

#[test]
fn parse_string_integer_literal_octal_prefix() {
    assert_eq!(parse_string_integer_literal("0o17").unwrap(), bi("15"));
    assert_eq!(parse_string_integer_literal("0O17").unwrap(), bi("15"));
}

#[test]
fn parse_string_integer_literal_binary_prefix() {
    assert_eq!(parse_string_integer_literal("0b101").unwrap(), bi("5"));
    assert_eq!(parse_string_integer_literal("0B1010").unwrap(), bi("10"));
}

#[test]
fn parse_string_integer_literal_trims_whitespace() {
    assert_eq!(parse_string_integer_literal(" 42 ").unwrap(), bi("42"));
    assert_eq!(parse_string_integer_literal("\t-7\n").unwrap(), bi("-7"));
    assert_eq!(parse_string_integer_literal("  0xFF  ").unwrap(), bi("255"));
}

#[test]
fn parse_string_integer_literal_trims_unicode_bom() {
    assert_eq!(
        parse_string_integer_literal("\u{FEFF}42\u{FEFF}").unwrap(),
        bi("42"),
    );
    assert_eq!(
        parse_string_integer_literal("\u{FEFF}-7").unwrap(),
        bi("-7"),
    );
}

#[test]
fn parse_string_integer_literal_rejects_nel_as_non_whitespace() {
    assert!(parse_string_integer_literal("\u{0085}42").is_err());
    assert!(parse_string_integer_literal("42\u{0085}").is_err());
    assert!(parse_string_integer_literal("\u{0085}42\u{0085}").is_err());
}

#[test]
fn parse_string_integer_literal_empty_string_is_zero() {
    assert_eq!(parse_string_integer_literal("").unwrap(), bi("0"));
    assert_eq!(parse_string_integer_literal("   ").unwrap(), bi("0"));
}

#[test]
fn parse_string_integer_literal_rejects_invalid_strings() {
    assert!(parse_string_integer_literal("abc").is_err());
    assert!(parse_string_integer_literal("0x").is_err());
    assert!(parse_string_integer_literal("0b").is_err());
    assert!(parse_string_integer_literal("12.5").is_err());
    assert!(parse_string_integer_literal("12n").is_err());
    assert_eq!(parse_string_integer_literal("01").unwrap(), bi("1"));
    assert!(parse_string_integer_literal("--5").is_err());
    assert!(parse_string_integer_literal("+-5").is_err());
    assert!(parse_string_integer_literal("0xZZ").is_err());
}

#[test]
fn parse_string_integer_literal_rejects_signed_non_decimal() {
    assert!(parse_string_integer_literal("-0x10").is_err());
    assert!(parse_string_integer_literal("+0x10").is_err());
    assert!(parse_string_integer_literal("-0X10").is_err());
    assert!(parse_string_integer_literal("-0o17").is_err());
    assert!(parse_string_integer_literal("+0o17").is_err());
    assert!(parse_string_integer_literal("-0b101").is_err());
    assert!(parse_string_integer_literal("+0b101").is_err());
}

#[test]
fn parse_string_integer_literal_rejects_bare_sign_and_internal_whitespace() {
    assert!(parse_string_integer_literal("+").is_err());
    assert!(parse_string_integer_literal("-").is_err());
    assert!(parse_string_integer_literal("+ 42").is_err());
    assert!(parse_string_integer_literal("- 42").is_err());
    assert!(parse_string_integer_literal("4 2").is_err());
    assert!(parse_string_integer_literal("  +  42  ").is_err());
}

#[test]
fn parse_string_integer_literal_accepts_decimal_with_leading_zero() {
    assert_eq!(parse_string_integer_literal("01").unwrap(), bi("1"));
    assert_eq!(parse_string_integer_literal("007").unwrap(), bi("7"));
    assert_eq!(parse_string_integer_literal("-01").unwrap(), bi("-1"));
    assert_eq!(parse_string_integer_literal("+007").unwrap(), bi("7"));
}

#[test]
fn parse_string_integer_literal_signed_hex_is_syntax_error() {
    let err = parse_string_integer_literal("-0x10").err().unwrap();
    assert_eq!(err.message, "Cannot convert -0x10 to a BigInt");
}

#[test]
fn parse_string_integer_literal_rejects_underscore_in_decimal() {
    assert!(parse_string_integer_literal("1_000").is_err());
    assert!(parse_string_integer_literal("1_000_000").is_err());
    assert!(parse_string_integer_literal("-1_000").is_err());
    assert!(parse_string_integer_literal("+1_000").is_err());
}

#[test]
fn parse_string_integer_literal_rejects_underscore_in_prefixed_hex() {
    assert!(parse_string_integer_literal("0xFF_FF").is_err());
    assert!(parse_string_integer_literal("0b1010_1010").is_err());
    assert!(parse_string_integer_literal("0o1_2_3").is_err());
}

#[test]
fn parse_string_integer_literal_returns_node_syntax_error_message() {
    for (text, expected) in [
        ("abc", "Cannot convert abc to a BigInt"),
        ("0x", "Cannot convert 0x to a BigInt"),
        ("12.5", "Cannot convert 12.5 to a BigInt"),
        (" abc ", "Cannot convert  abc  to a BigInt"),
        ("1_0", "Cannot convert 1_0 to a BigInt"),
        ("0b2", "Cannot convert 0b2 to a BigInt"),
    ] {
        let err = parse_string_integer_literal(text).err().unwrap();
        assert_eq!(err.message, expected, "literal {text:?}");
    }
}

#[test]
fn bigint_new_parses_hex_with_prefix() {
    assert_eq!(*b("0x10").value(), bi("16"));
}

#[test]
fn bigint_new_trims_whitespace() {
    assert_eq!(*b(" 42 ").value(), bi("42"));
}

#[test]
fn bigint_new_empty_string_is_zero() {
    assert_eq!(*b("").value(), bi("0"));
}

#[test]
fn bigint_new_invalid_string_panics_with_bigint_syntax_error() {
    let result = std::panic::catch_unwind(|| {
        let _ = __ts_aot_bigint_new("not-a-number");
    });
    let payload = result.expect_err("invalid BigInt literal must panic");
    let syntax_err = payload
        .downcast_ref::<BigIntSyntaxError>()
        .expect("panic payload must be BigIntSyntaxError");
    assert_eq!(
        syntax_err.message,
        "Cannot convert not-a-number to a BigInt"
    );
}

#[test]
fn bigint_parse_syntax_error_is_catchable_as_a_node_syntax_error() {
    let result = std::panic::catch_unwind(|| {
        let _ = __ts_aot_bigint_new("abc");
    });
    let payload = result.expect_err("invalid BigInt literal must panic");
    let caught = __ts_aot_catch_bind(&*payload);
    let CaughtValue::Str(units) = caught else {
        panic!("BigInt syntax error must recover as a string payload");
    };
    assert_eq!(
        String::from_utf16(&units).expect("error message is valid UTF-16"),
        "SyntaxError: Cannot convert abc to a BigInt"
    );
}

#[test]
fn bigint_shl_by_zero_is_identity() {
    assert_eq!(*__ts_aot_bigint_shl(&b("42"), &b("0")).value(), bi("42"));
}

#[test]
fn bigint_shr_by_zero_is_identity() {
    assert_eq!(*__ts_aot_bigint_shr(&b("42"), &b("0")).value(), bi("42"));
}

#[test]
fn bigint_shl_by_positive_count() {
    assert_eq!(*__ts_aot_bigint_shl(&b("1"), &b("4")).value(), bi("16"));
    assert_eq!(*__ts_aot_bigint_shl(&b("3"), &b("2")).value(), bi("12"));
}

#[test]
fn bigint_shr_by_positive_count_preserves_sign() {
    let r = __ts_aot_bigint_shr(&b("-256"), &b("3"));
    assert_eq!(*r.value(), bi("-32"));
}

#[test]
fn bigint_shl_rejects_result_bits_above_the_node_limit() {
    let result = std::panic::catch_unwind(|| {
        let _ = __ts_aot_bigint_shl(&b("1"), &b("1073741824"));
    });
    let msg = panic_text(result.expect_err("result above 2^30 bits must panic"));
    assert_eq!(msg, "RangeError: Maximum BigInt size exceeded");
    assert_eq!(
        *__ts_aot_bigint_shl(&b("0"), &b("1073741824")).value(),
        bi("0"),
        "the zero short-circuit must still accept counts above the result limit"
    );
}

#[test]
fn bigint_shl_accepts_small_results_below_the_node_limit() {
    assert_eq!(
        *__ts_aot_bigint_shl(&b("1"), &b("1000")).value(),
        bi("1") << 1000u32
    );
    assert_eq!(
        *__ts_aot_bigint_shl(&b("-3"), &b("17")).value(),
        bi("-393216")
    );
}

#[test]
fn bigint_shr_by_u32_max_count_preserves_sign_zero_extend() {
    let r = __ts_aot_bigint_shr(&b("-1"), &b("4294967295"));
    assert_eq!(
        *r.value(),
        bi("-1"),
        "u32::MAX shift on -1 stays -1 for arithmetic shr"
    );
}

#[test]
fn bigint_shl_by_negative_count_reverses_to_shr() {
    let r = __ts_aot_bigint_shl(&b("42"), &b("-1"));
    assert_eq!(*r.value(), bi("21"), "shl by -1 == shr by 1");
}

#[test]
fn bigint_shr_by_negative_count_reverses_to_shl() {
    let r = __ts_aot_bigint_shr(&b("42"), &b("-1"));
    assert_eq!(*r.value(), bi("84"), "shr by -1 == shl by 1");
}

#[test]
fn bigint_shl_by_negative_count_at_min_i64_uses_magnitude_safely() {
    let r = __ts_aot_bigint_shl(&b("0"), &b("-9223372036854775808"));
    assert_eq!(*r.value(), bi("0"), "shr by 2^63 on 0 stays 0");
}

#[test]
fn bigint_shl_by_huge_positive_count_throws_range_error() {
    let result = std::panic::catch_unwind(|| {
        let _ = __ts_aot_bigint_shl(&b("1"), &b("1267650600228229401496703205376"));
    });
    let msg = panic_text(result.expect_err("huge shift must panic"));
    assert_eq!(msg, "RangeError: Maximum BigInt size exceeded");
}

#[test]
fn bigint_shr_by_huge_positive_count_is_zero_for_positive() {
    let r = __ts_aot_bigint_shr(&b("1"), &b("1267650600228229401496703205376"));
    assert_eq!(*r.value(), bi("0"));
}

#[test]
fn bigint_shr_by_huge_positive_count_is_minus_one_for_negative() {
    let r = __ts_aot_bigint_shr(&b("-1"), &b("1267650600228229401496703205376"));
    assert_eq!(*r.value(), bi("-1"));
}

#[test]
fn bigint_shr_by_huge_negative_count_throws_range_error() {
    let result = std::panic::catch_unwind(|| {
        let _ = __ts_aot_bigint_shr(&b("1"), &b("-1267650600228229401496703205376"));
    });
    let msg = panic_text(result.expect_err("huge negative shift must panic"));
    assert_eq!(msg, "RangeError: Maximum BigInt size exceeded");
}

#[test]
fn bigint_shl_by_huge_negative_count_is_zero() {
    let r = __ts_aot_bigint_shl(&b("1"), &b("-1267650600228229401496703205376"));
    assert_eq!(*r.value(), bi("0"));
}

#[test]
fn bigint_shl_by_huge_count_keeps_zero() {
    let r = __ts_aot_bigint_shl(&b("0"), &b("1267650600228229401496703205376"));
    assert_eq!(*r.value(), bi("0"));
}

#[test]
fn bigint_shl_by_positive_count_65() {
    let baseline = __ts_aot_bigint_shl(&b("1"), &b("64"));
    assert_eq!(*baseline.value(), bi("18446744073709551616"));
    let r = __ts_aot_bigint_shl(&b("1"), &b("65"));
    assert_eq!(*r.value(), bi("36893488147419103232"));
}

#[test]
fn bigint_shl_by_count_above_max_throws_range_error() {
    let result = std::panic::catch_unwind(|| {
        let _ = __ts_aot_bigint_shl(&b("1"), &b("4294967296"));
    });
    let msg = panic_text(result.expect_err("shift above node's limit must panic"));
    assert_eq!(msg, "RangeError: Maximum BigInt size exceeded");
}

#[test]
fn bigint_shr_by_count_above_max_is_zero() {
    let r = __ts_aot_bigint_shr(&b("256"), &b("4294967296"));
    assert_eq!(*r.value(), bi("0"));
}

#[test]
fn bigint_shr_by_negative_count_above_max_throws_range_error() {
    let result = std::panic::catch_unwind(|| {
        let _ = __ts_aot_bigint_shr(&b("256"), &b("-4294967296"));
    });
    let msg = panic_text(result.expect_err("negative shift above node's limit must panic"));
    assert_eq!(msg, "RangeError: Maximum BigInt size exceeded");
}

#[test]
fn bigint_new_preserves_small_value() {
    assert_eq!(*b("42").value(), bi("42"));
}

#[test]
fn bigint_new_preserves_large_value() {
    assert_eq!(
        *b("99999999999999999999").value(),
        bi("99999999999999999999")
    );
}

#[test]
fn bigint_new_accepts_zero() {
    assert_eq!(*b("0").value(), bi("0"));
}

#[test]
fn bigint_new_accepts_negative() {
    assert_eq!(*b("-7").value(), bi("-7"));
}

#[test]
fn bigint_new_accepts_decimal_with_many_digits() {
    assert_eq!(*b("255").value(), bi("255"));
}

#[test]
fn bigint_handle_is_cloneable() {
    let h = b("123");
    let h2 = h.clone();
    assert_eq!(*h.value(), *h2.value());
}

#[test]
fn bigint_handle_clone_shares_storage() {
    let h = b("123");
    let h2 = h.clone();
    assert!(std::ptr::eq(h.value(), h2.value()));
}

#[test]
fn bigint_add_combines_two_handles() {
    let r = __ts_aot_bigint_add(&b("40"), &b("2"));
    assert_eq!(*r.value(), bi("42"));
}

#[test]
fn bigint_add_with_negative_yields_difference() {
    let r = __ts_aot_bigint_add(&b("10"), &b("-3"));
    assert_eq!(*r.value(), bi("7"));
}

#[test]
fn bigint_sub_yields_difference() {
    let r = __ts_aot_bigint_sub(&b("10"), &b("3"));
    assert_eq!(*r.value(), bi("7"));
}

#[test]
fn bigint_mul_multiplies() {
    let r = __ts_aot_bigint_mul(&b("6"), &b("7"));
    assert_eq!(*r.value(), bi("42"));
}

#[test]
fn bigint_div_rounds_toward_zero() {
    let r = __ts_aot_bigint_div(&b("7"), &b("2"));
    assert_eq!(*r.value(), bi("3"));
}

#[test]
fn bigint_div_negative_dividend_rounds_toward_zero() {
    let r = __ts_aot_bigint_div(&b("-7"), &b("2"));
    assert_eq!(*r.value(), bi("-3"));
}

#[test]
fn bigint_rem_yields_remainder() {
    let r = __ts_aot_bigint_rem(&b("7"), &b("3"));
    assert_eq!(*r.value(), bi("1"));
}

#[test]
fn bigint_div_by_zero_throws_range_error() {
    let result = std::panic::catch_unwind(|| {
        let _ = __ts_aot_bigint_div(&b("42"), &b("0"));
    });
    assert!(result.is_err());
    let msg = result.unwrap_err();
    let msg_str = msg
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| msg.downcast_ref::<&str>().copied())
        .expect("panic message must be String or &str");
    assert!(
        msg_str.contains("RangeError"),
        "Expected RangeError in panic message, got: {msg_str:?}",
    );
}

#[test]
fn bigint_rem_by_zero_throws_range_error() {
    let result = std::panic::catch_unwind(|| {
        let _ = __ts_aot_bigint_rem(&b("42"), &b("0"));
    });
    assert!(result.is_err());
    let msg = result.unwrap_err();
    let msg_str = msg
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| msg.downcast_ref::<&str>().copied())
        .expect("panic message must be String or &str");
    assert!(
        msg_str.contains("RangeError"),
        "Expected RangeError in panic message, got: {msg_str:?}",
    );
}

#[test]
fn bigint_neg_flips_sign() {
    let r = __ts_aot_bigint_neg(&b("42"));
    assert_eq!(*r.value(), bi("-42"));
    let r2 = __ts_aot_bigint_neg(&b("-42"));
    assert_eq!(*r2.value(), bi("42"));
}

#[test]
fn bigint_not_bitwise_complement() {
    let r = __ts_aot_bigint_not(&b("0"));
    assert_eq!(*r.value(), BigInt::from(-1));
}

#[test]
fn bigint_pow_raises_the_base() {
    let r = __ts_aot_bigint_pow(&b("2"), &b("3"));
    assert_eq!(*r.value(), bi("8"));
    let negative = __ts_aot_bigint_pow(&b("-2"), &b("3"));
    assert_eq!(*negative.value(), bi("-8"));
    let even = __ts_aot_bigint_pow(&b("-2"), &b("2"));
    assert_eq!(*even.value(), bi("4"));
    let zero = __ts_aot_bigint_pow(&b("2"), &b("0"));
    assert_eq!(*zero.value(), bi("1"));
    let zero_base = __ts_aot_bigint_pow(&b("0"), &b("0"));
    assert_eq!(*zero_base.value(), bi("1"));
}

#[test]
fn bigint_pow_with_a_negative_exponent_throws_range_error() {
    let result = std::panic::catch_unwind(|| {
        let _ = __ts_aot_bigint_pow(&b("2"), &b("-1"));
    });
    assert!(result.is_err());
    let msg = result.unwrap_err();
    let msg_str = msg
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| msg.downcast_ref::<&str>().copied())
        .expect("panic message must be String or &str");
    assert!(
        msg_str.contains("RangeError: Exponent must be positive"),
        "Expected node's RangeError message, got: {msg_str:?}",
    );
}

#[test]
fn bigint_pow_with_an_unrepresentable_exponent_throws_range_error() {
    let result = std::panic::catch_unwind(|| {
        let _ = __ts_aot_bigint_pow(&b("2"), &b("4294967296"));
    });
    assert!(result.is_err());
    let msg = result.unwrap_err();
    let msg_str = msg
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| msg.downcast_ref::<&str>().copied())
        .expect("panic message must be String or &str");
    assert!(
        msg_str.contains("RangeError"),
        "Expected a RangeError in the panic message, got: {msg_str:?}",
    );
}

#[test]
fn bigint_lt_compares() {
    assert!(__ts_aot_bigint_lt(&b("1"), &b("2")));
    assert!(!__ts_aot_bigint_lt(&b("2"), &b("2")));
    assert!(!__ts_aot_bigint_lt(&b("3"), &b("2")));
}

#[test]
fn bigint_le_compares() {
    assert!(__ts_aot_bigint_le(&b("2"), &b("2")));
    assert!(__ts_aot_bigint_le(&b("1"), &b("2")));
    assert!(!__ts_aot_bigint_le(&b("3"), &b("2")));
}

#[test]
fn bigint_gt_compares() {
    assert!(__ts_aot_bigint_gt(&b("3"), &b("2")));
    assert!(!__ts_aot_bigint_gt(&b("2"), &b("2")));
    assert!(!__ts_aot_bigint_gt(&b("1"), &b("2")));
}

#[test]
fn bigint_ge_compares() {
    assert!(__ts_aot_bigint_ge(&b("2"), &b("2")));
    assert!(__ts_aot_bigint_ge(&b("3"), &b("2")));
    assert!(!__ts_aot_bigint_ge(&b("1"), &b("2")));
}

#[test]
fn bigint_eq_compares() {
    assert!(__ts_aot_bigint_eq(&b("42"), &b("42")));
    assert!(!__ts_aot_bigint_eq(&b("42"), &b("43")));
    assert!(!__ts_aot_bigint_eq(&b("42"), &b("-42")));
}

#[test]
fn bigint_neq_compares() {
    assert!(!__ts_aot_bigint_neq(&b("42"), &b("42")));
    assert!(__ts_aot_bigint_neq(&b("42"), &b("43")));
}

#[test]
fn bigint_to_string_renders_decimal() {
    let s = __ts_aot_bigint_to_string(&b("123456789012345678901234567890"), None);
    assert_eq!(s, "123456789012345678901234567890");
}

#[test]
fn bigint_to_string_renders_negative() {
    let s = __ts_aot_bigint_to_string(&b("-42"), None);
    assert_eq!(s, "-42");
}

#[test]
fn bigint_to_string_supports_radix_2() {
    let s = __ts_aot_bigint_to_string(&b("10"), Some(2));
    assert_eq!(s, "1010");
}

#[test]
fn bigint_to_string_supports_radix_16() {
    let s = __ts_aot_bigint_to_string(&b("255"), Some(16));
    assert_eq!(s, "ff");
}

#[test]
fn bigint_to_string_supports_radix_36() {
    let s = __ts_aot_bigint_to_string(&b("35"), Some(36));
    assert_eq!(s, "z");
}

#[test]
fn bigint_to_string_negative_with_radix() {
    let s = __ts_aot_bigint_to_string(&b("-255"), Some(16));
    assert_eq!(s, "-ff");
}

#[test]
fn bigint_to_string_rejects_radix_0() {
    let result = std::panic::catch_unwind(|| {
        let _ = __ts_aot_bigint_to_string(&b("42"), Some(0));
    });
    let msg = panic_text(result.expect_err("radix 0 must panic"));
    assert_eq!(
        msg,
        "RangeError: toString() radix argument must be between 2 and 36"
    );
}

#[test]
fn bigint_to_string_rejects_radix_1() {
    let result = std::panic::catch_unwind(|| {
        let _ = __ts_aot_bigint_to_string(&b("42"), Some(1));
    });
    let msg = panic_text(result.expect_err("radix 1 must panic"));
    assert_eq!(
        msg,
        "RangeError: toString() radix argument must be between 2 and 36"
    );
}

#[test]
fn bigint_to_string_rejects_radix_37() {
    let result = std::panic::catch_unwind(|| {
        let _ = __ts_aot_bigint_to_string(&b("42"), Some(37));
    });
    let msg = panic_text(result.expect_err("radix 37 must panic"));
    assert_eq!(
        msg,
        "RangeError: toString() radix argument must be between 2 and 36"
    );
}

#[test]
fn bigint_to_string_rejects_radix_negative() {
    let result = std::panic::catch_unwind(|| {
        let _ = __ts_aot_bigint_to_string(&b("42"), Some(-2));
    });
    let msg = panic_text(result.expect_err("negative radix must panic"));
    assert_eq!(
        msg,
        "RangeError: toString() radix argument must be between 2 and 36"
    );
}

#[test]
fn bigint_to_number_within_f64_precision() {
    let n = __ts_aot_bigint_to_number(&b("42"));
    assert!((n - 42.0).abs() < f64::EPSILON);
}

#[test]
fn bigint_to_number_for_large_value_loses_precision_but_returns_f64() {
    let n = __ts_aot_bigint_to_number(&b("99999999999999999999"));
    assert!(n.is_finite());
}

#[test]
fn bigint_is_zero_and_is_negative_via_value() {
    let zero = bi("0");
    let one = bi("1");
    let neg_one = bi("-1");
    assert!(zero.is_zero());
    assert!(!zero.is_negative());
    assert!(!one.is_negative());
    assert!(!one.is_zero());
    assert!(neg_one.is_negative());
    assert!(!neg_one.is_zero());
}

fn panic_text(payload: Box<dyn std::any::Any + Send>) -> String {
    payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_owned()))
        .unwrap_or_default()
}

#[test]
fn bigint_shr_by_1000_is_zero() {
    let r = __ts_aot_bigint_shr(&b("42"), &b("1000"));
    assert_eq!(*r.value(), bi("0"));
}

#[test]
fn bigint_shl_by_3_is_336() {
    let r = __ts_aot_bigint_shl(&b("42"), &b("3"));
    assert_eq!(*r.value(), bi("336"));
}

#[test]
fn bigint_pow_handles_large_special_bases() {
    assert_eq!(*__ts_aot_bigint_pow(&b("0"), &b("5")).value(), bi("0"));
    assert_eq!(
        *__ts_aot_bigint_pow(&b("0"), &b("1267650600228229401496703205376")).value(),
        bi("0")
    );
    assert_eq!(
        *__ts_aot_bigint_pow(&b("1"), &b("1267650600228229401496703205376")).value(),
        bi("1")
    );
    assert_eq!(*__ts_aot_bigint_pow(&b("-1"), &b("3")).value(), bi("-1"));
    assert_eq!(
        *__ts_aot_bigint_pow(&b("-1"), &b("1267650600228229401496703205376")).value(),
        bi("1")
    );
    assert_eq!(
        *__ts_aot_bigint_pow(&b("-1"), &b("1267650600228229401496703205377")).value(),
        bi("-1")
    );
    assert_eq!(*__ts_aot_bigint_pow(&b("2"), &b("10")).value(), bi("1024"));
    assert_eq!(*__ts_aot_bigint_pow(&b("2"), &b("0")).value(), bi("1"));
    assert_eq!(*__ts_aot_bigint_pow(&b("0"), &b("0")).value(), bi("1"));
}

#[test]
fn bigint_pow_rejects_results_above_the_node_size_limit() {
    let result = std::panic::catch_unwind(|| {
        let _ = __ts_aot_bigint_pow(&b("2"), &b("1073741824"));
    });
    let msg = panic_text(result.expect_err("over-limit result must panic"));
    assert_eq!(msg, "RangeError: Maximum BigInt size exceeded");
    let result = std::panic::catch_unwind(|| {
        let _ = __ts_aot_bigint_pow(&b("3"), &b("1000000000"));
    });
    let msg = panic_text(result.expect_err("three to the billion exceeds the bit limit"));
    assert_eq!(msg, "RangeError: Maximum BigInt size exceeded");
}

#[test]
fn bigint_pow_accepts_results_within_the_node_size_limit() {
    assert_eq!(
        *__ts_aot_bigint_pow(&b("3"), &b("100")).value(),
        bi("3").pow(100u32)
    );
    assert_eq!(
        *__ts_aot_bigint_pow(&b("-2"), &b("1000")).value(),
        bi("2").pow(1000u32)
    );
}

#[test]
fn bigint_pow_rejects_huge_exponent_before_allocating() {
    let result = std::panic::catch_unwind(|| {
        let _ = __ts_aot_bigint_pow(&b("2"), &b("1267650600228229401496703205376"));
    });
    let msg = panic_text(result.expect_err("huge exponent must panic"));
    assert_eq!(msg, "RangeError: Maximum BigInt size exceeded");
}

#[test]
fn bigint_from_number_converts_integral_numbers() {
    assert_eq!(*__ts_aot_bigint_from_number(5.0).value(), bi("5"));
    assert_eq!(*__ts_aot_bigint_from_number(-5.0).value(), bi("-5"));
    assert_eq!(*__ts_aot_bigint_from_number(0.0).value(), bi("0"));
    assert_eq!(*__ts_aot_bigint_from_number(-0.0).value(), bi("0"));
    assert_eq!(
        *__ts_aot_bigint_from_number(1e21).value(),
        bi("1000000000000000000000")
    );
    assert_eq!(
        *__ts_aot_bigint_from_number(9_007_199_254_740_993.0).value(),
        bi("9007199254740992")
    );
    assert_eq!(
        *__ts_aot_bigint_from_number(18_446_744_073_709_551_616.0).value(),
        bi("18446744073709551616")
    );
}

#[test]
fn bigint_from_number_rejects_non_integers() {
    for value in [2.5, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let result = std::panic::catch_unwind(|| {
            let _ = __ts_aot_bigint_from_number(value);
        });
        let msg = panic_text(result.expect_err("non-integer must panic"));
        assert!(
            msg.contains("RangeError: The number ") && msg.contains("is not an integer"),
            "Expected node's RangeError message, got: {msg:?}",
        );
    }
}

#[test]
fn bigint_as_int_n_wraps() {
    assert_eq!(*__ts_aot_bigint_as_int_n(8.0, &b("255")).value(), bi("-1"));
    assert_eq!(
        *__ts_aot_bigint_as_int_n(8.0, &b("128")).value(),
        bi("-128")
    );
    assert_eq!(*__ts_aot_bigint_as_int_n(0.0, &b("5")).value(), bi("0"));
    assert_eq!(
        *__ts_aot_bigint_as_int_n(8.0, &b("-129")).value(),
        bi("127")
    );
    assert_eq!(*__ts_aot_bigint_as_int_n(8.0, &b("3")).value(), bi("3"));
    assert_eq!(
        *__ts_aot_bigint_as_int_n(64.0, &b("-9223372036854775808")).value(),
        bi("-9223372036854775808")
    );
}

#[test]
fn bigint_as_uint_n_wraps() {
    assert_eq!(*__ts_aot_bigint_as_uint_n(8.0, &b("-1")).value(), bi("255"));
    assert_eq!(*__ts_aot_bigint_as_uint_n(0.0, &b("5")).value(), bi("0"));
    assert_eq!(*__ts_aot_bigint_as_uint_n(8.0, &b("256")).value(), bi("0"));
}

#[test]
fn bigint_as_n_truncates_negative_fractional_bits_to_zero() {
    for bits in [-0.5, -1e-9, 0.9] {
        assert_eq!(
            *__ts_aot_bigint_as_int_n(bits, &b("5")).value(),
            bi("0"),
            "asIntN({bits}, 5n)"
        );
        assert_eq!(
            *__ts_aot_bigint_as_uint_n(bits, &b("5")).value(),
            bi("0"),
            "asUintN({bits}, 5n)"
        );
    }
}

#[test]
fn bigint_as_n_rejects_negative_bits() {
    for result in [
        std::panic::catch_unwind(|| {
            let _ = __ts_aot_bigint_as_int_n(-1.0, &b("5"));
        }),
        std::panic::catch_unwind(|| {
            let _ = __ts_aot_bigint_as_uint_n(-1.0, &b("5"));
        }),
    ] {
        let msg = panic_text(result.expect_err("negative bits must panic"));
        assert_eq!(
            msg,
            "RangeError: Invalid value: not (convertible to) a safe integer"
        );
    }
}

#[test]
fn bigint_as_n_rejects_bits_above_the_safe_integer_limit() {
    let too_large = 9_007_199_254_740_992.0_f64;
    assert_eq!(too_large, 2_f64.powi(53));
    for result in [
        std::panic::catch_unwind(|| {
            let _ = __ts_aot_bigint_as_int_n(too_large, &b("5"));
        }),
        std::panic::catch_unwind(|| {
            let _ = __ts_aot_bigint_as_uint_n(too_large, &b("5"));
        }),
    ] {
        let msg = panic_text(result.expect_err("bits 2^53 must panic"));
        assert_eq!(
            msg,
            "RangeError: Invalid value: not (convertible to) a safe integer"
        );
    }
    let max = 9_007_199_254_740_991.0;
    assert_eq!(*__ts_aot_bigint_as_int_n(max, &b("1")).value(), bi("1"));
    assert_eq!(*__ts_aot_bigint_as_uint_n(max, &b("1")).value(), bi("1"));
}

#[test]
fn bigint_invalid_argument_messages_match_node() {
    for (kind, value, expected) in [
        (
            0.0,
            0.0,
            "TypeError: Cannot convert a BigInt value to a number",
        ),
        (1.0, 5.0, "TypeError: Cannot convert 5 to a BigInt"),
        (2.0, 0.0, "TypeError: Cannot convert undefined to a BigInt"),
        (3.0, 0.0, "TypeError: Cannot convert null to a BigInt"),
    ] {
        let result = std::panic::catch_unwind(|| {
            __ts_aot_bigint_invalid_bits(kind, value);
        });
        let msg = panic_text(result.expect_err("invalid BigInt arguments must throw"));
        assert_eq!(msg, expected);
    }
}

#[test]
fn bigint_as_int_n_treats_nan_bits_as_zero() {
    let r = __ts_aot_bigint_as_int_n(f64::NAN, &b("5"));
    assert_eq!(*r.value(), bi("0"));
}
