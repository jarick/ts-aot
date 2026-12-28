use ts_aot_runtime::{
    __ts_aot_number_to_exponential, __ts_aot_number_to_fixed, __ts_aot_number_to_precision,
    __ts_aot_number_to_string, CaughtValue, Ctx, Host, run_in_arena,
};

fn with_ctx<R>(f: impl for<'a> FnOnce(&Ctx<'a>) -> R) -> R {
    struct H;
    impl Host for H {}
    run_in_arena(&H, f)
}

fn to_string(value: f64, radix: Option<i32>) -> String {
    with_ctx(|ctx| __ts_aot_number_to_string(ctx, value, radix).to_std_string_lossy())
}

fn to_fixed(value: f64, digits: Option<i32>) -> String {
    with_ctx(|ctx| __ts_aot_number_to_fixed(ctx, value, digits).to_std_string_lossy())
}

fn to_exponential(value: f64, digits: Option<i32>) -> String {
    with_ctx(|ctx| __ts_aot_number_to_exponential(ctx, value, digits).to_std_string_lossy())
}

fn to_precision(value: f64, precision: Option<i32>) -> String {
    with_ctx(|ctx| __ts_aot_number_to_precision(ctx, value, precision).to_std_string_lossy())
}

fn panic_message(f: impl FnOnce()) -> String {
    let payload =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).expect_err("the call must throw");
    payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| {
            payload
                .downcast_ref::<&str>()
                .map(|text| (*text).to_owned())
        })
        .expect("the thrown value must be a string")
}

#[test]
fn number_to_string_matches_the_ecmascript_matrix() {
    for (value, expected) in [
        (0.0, "0"),
        (-0.0, "0"),
        (1.0, "1"),
        (-1.0, "-1"),
        (1.5, "1.5"),
        (0.1 + 0.2, "0.30000000000000004"),
        (1e21, "1e+21"),
        (1e-7, "1e-7"),
        (123_456_789_012_345_680_000.0, "123456789012345680000"),
        (f64::NAN, "NaN"),
        (f64::INFINITY, "Infinity"),
        (f64::NEG_INFINITY, "-Infinity"),
        (5e-324, "5e-324"),
        (1.797_693_134_862_315_7e308, "1.7976931348623157e+308"),
    ] {
        assert_eq!(to_string(value, None), expected, "value {value}");
    }
}

#[test]
fn number_to_string_radix_matches_the_ecmascript_matrix() {
    for (value, radix, expected) in [
        (255.0, 16, "ff"),
        (255.0, 2, "11111111"),
        (-10.0, 36, "-a"),
        (0.5, 2, "0.1"),
        (1e21, 16, "3635c9adc5dea00000"),
        (f64::NAN, 16, "NaN"),
        (f64::INFINITY, 16, "Infinity"),
    ] {
        assert_eq!(to_string(value, Some(radix)), expected, "value {value}");
    }
}

#[test]
fn number_to_string_radix_fractional_non_power_of_two_matches_node() {
    for (value, radix, expected) in [
        (0.5, 3, "0.1111111111111111111111111111111112"),
        (0.1, 3, "0.0022002200220022002200220022002201"),
        (1.0 / 3.0, 3, "0.1"),
        (255.0, 3, "100110"),
        (1234.5, 3, "1200201.111111111111111111111111112"),
        (0.1, 7, "0.04620462046204620463"),
        (
            0.300_000_000_000_000_04,
            3,
            "0.022002200220022002200220022002201",
        ),
        (123.456, 7, "234.312256641535441"),
        (
            1e-7,
            3,
            "0.000000000000001102202000221202012122200220020101",
        ),
        (
            1e21,
            2,
            "1101100011010111001001101011011100010111011110101000000000000000000000",
        ),
        (1e21, 8, "154327115334273650000000"),
        (1e21, 16, "3635c9adc5dea00000"),
    ] {
        assert_eq!(
            to_string(value, Some(radix)),
            expected,
            "value {value} radix {radix}"
        );
    }
}

#[test]
fn number_to_string_radix_large_integer_non_power_of_two_diverges_from_node() {
    assert_eq!(
        to_string(1e21, Some(3)),
        "100010202110111202020110202012022202010121001"
    );
    assert_eq!(to_string(1e21, Some(7)), "5135235413265003022550266");
    assert_ne!(
        to_string(1e21, Some(3)),
        "100010202110111202020110202012022200000000000"
    );
    assert_ne!(to_string(1e21, Some(7)), "5135235413265003022600000");
}

#[test]
fn number_to_fixed_matches_the_ecmascript_matrix() {
    for (value, digits, expected) in [
        (0.0, 2, "0.00"),
        (-0.0, 2, "0.00"),
        (1.0, 2, "1.00"),
        (-1.0, 2, "-1.00"),
        (1.5, 2, "1.50"),
        (0.1 + 0.2, 2, "0.30"),
        (1e21, 2, "1e+21"),
        (1e-7, 2, "0.00"),
        (123_456_789_012_345_680_000.0, 2, "123456789012345683968.00"),
        (f64::NAN, 2, "NaN"),
        (f64::INFINITY, 2, "Infinity"),
        (f64::NEG_INFINITY, 2, "-Infinity"),
        (5e-324, 2, "0.00"),
        (1.005, 2, "1.00"),
        (2.5, 0, "3"),
        (-2.5, 0, "-3"),
        (1.0, 0, "1"),
    ] {
        assert_eq!(
            to_fixed(value, Some(digits)),
            expected,
            "value {value} digits {digits}"
        );
    }
    assert_eq!(to_fixed(2.5, None), "3");
}

#[test]
fn number_to_exponential_matches_the_ecmascript_matrix() {
    for (value, expected) in [
        (0.0, "0e+0"),
        (-0.0, "0e+0"),
        (1.0, "1e+0"),
        (-1.0, "-1e+0"),
        (1.5, "1.5e+0"),
        (0.1 + 0.2, "3.0000000000000004e-1"),
        (1e21, "1e+21"),
        (1e-7, "1e-7"),
        (123_456_789_012_345_680_000.0, "1.2345678901234568e+20"),
        (f64::NAN, "NaN"),
        (f64::INFINITY, "Infinity"),
        (f64::NEG_INFINITY, "-Infinity"),
        (5e-324, "5e-324"),
        (1.797_693_134_862_315_7e308, "1.7976931348623157e+308"),
        (255.0, "2.55e+2"),
    ] {
        assert_eq!(to_exponential(value, None), expected, "value {value}");
    }
    for (value, digits, expected) in [
        (0.0, 2, "0.00e+0"),
        (-0.0, 2, "0.00e+0"),
        (1.0, 2, "1.00e+0"),
        (-1.0, 2, "-1.00e+0"),
        (1.5, 2, "1.50e+0"),
        (0.1 + 0.2, 2, "3.00e-1"),
        (1e21, 2, "1.00e+21"),
        (1e-7, 2, "1.00e-7"),
        (123_456_789_012_345_680_000.0, 2, "1.23e+20"),
        (f64::NAN, 2, "NaN"),
        (f64::INFINITY, 2, "Infinity"),
        (f64::NEG_INFINITY, 2, "-Infinity"),
        (5e-324, 2, "4.94e-324"),
        (1.797_693_134_862_315_7e308, 2, "1.80e+308"),
        (255.0, 2, "2.55e+2"),
    ] {
        assert_eq!(
            to_exponential(value, Some(digits)),
            expected,
            "value {value} digits {digits}"
        );
    }
}

#[test]
fn number_to_precision_matches_the_ecmascript_matrix() {
    for (value, precision, expected) in [
        (0.0, 4, "0.000"),
        (-0.0, 4, "0.000"),
        (1.0, 4, "1.000"),
        (-1.0, 4, "-1.000"),
        (1.5, 4, "1.500"),
        (0.1 + 0.2, 4, "0.3000"),
        (1e21, 4, "1.000e+21"),
        (1e-7, 4, "1.000e-7"),
        (123_456_789_012_345_680_000.0, 4, "1.235e+20"),
        (f64::NAN, 4, "NaN"),
        (f64::INFINITY, 4, "Infinity"),
        (f64::NEG_INFINITY, 4, "-Infinity"),
        (5e-324, 4, "4.941e-324"),
        (1.797_693_134_862_315_7e308, 4, "1.798e+308"),
        (123.456, 4, "123.5"),
        (0.000_001_234, 2, "0.0000012"),
        (1e21, 3, "1.00e+21"),
        (0.0, 3, "0.00"),
        (-0.0, 3, "0.00"),
    ] {
        assert_eq!(
            to_precision(value, Some(precision)),
            expected,
            "value {value} precision {precision}"
        );
    }
    assert_eq!(to_precision(1.5, None), "1.5");
    assert_eq!(to_precision(-0.0, None), "0");
}

#[test]
fn out_of_range_arguments_throw_range_errors_with_node_messages() {
    assert_eq!(
        panic_message(|| {
            let _ = to_fixed(1.0, Some(101));
        }),
        "RangeError: toFixed() digits argument must be between 0 and 100"
    );
    assert_eq!(
        panic_message(|| {
            let _ = to_fixed(1.0, Some(-1));
        }),
        "RangeError: toFixed() digits argument must be between 0 and 100"
    );
    assert_eq!(
        panic_message(|| {
            let _ = to_exponential(1.0, Some(101));
        }),
        "RangeError: toExponential() argument must be between 0 and 100"
    );
    assert_eq!(
        panic_message(|| {
            let _ = to_precision(1.0, Some(0));
        }),
        "RangeError: toPrecision() argument must be between 1 and 100"
    );
    assert_eq!(
        panic_message(|| {
            let _ = to_string(1.0, Some(37));
        }),
        "RangeError: toString() radix argument must be between 2 and 36"
    );
    assert_eq!(
        panic_message(|| {
            let _ = to_fixed(f64::NAN, Some(101));
        }),
        "RangeError: toFixed() digits argument must be between 0 and 100"
    );
}

#[test]
fn non_finite_values_skip_the_exponential_and_precision_range_checks() {
    assert_eq!(to_exponential(f64::NAN, Some(101)), "NaN");
    assert_eq!(to_exponential(f64::INFINITY, Some(-1)), "Infinity");
    assert_eq!(to_precision(f64::NAN, Some(0)), "NaN");
    assert_eq!(to_precision(f64::NEG_INFINITY, Some(101)), "-Infinity");
}

#[test]
fn caught_numbers_use_the_same_to_string_algorithm() {
    assert_eq!(CaughtValue::Number(-0.0).to_string(), "0");
    assert_eq!(CaughtValue::Number(1e21).to_string(), "1e+21");
    assert_eq!(
        CaughtValue::Number(0.1 + 0.2).to_string(),
        "0.30000000000000004"
    );
    assert_eq!(CaughtValue::Number(f64::INFINITY).to_string(), "Infinity");
}
