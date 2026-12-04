use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};
use ts_aot_test_support::run_generated_crate;

fn compile(source: &str) -> DriverOutput {
    Driver::new().compile_source(
        "test.ts",
        source,
        &CompileOptions {
            emit: EmitStage::Rust,
            module: true,
        },
    )
}

fn run_checks(package: &str, source: &str, checks: &str) {
    let out = compile(source);
    assert!(
        !out.has_errors(),
        "must compile through the full pipeline; got {:?}",
        out.diagnostics
    );
    let rust = out
        .rust_source
        .expect("emit-rust must populate rust_source");
    let main = format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\nstruct NoHost;\nimpl Host for NoHost {{}}\n\n\
         fn main() {{\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n{checks}    println!(\"ok\");\n}}\n"
    );
    let stdout = run_generated_crate(package, &rust, &main);
    assert!(stdout.contains("ok"), "got stdout:\n{stdout}");
}

const TYPED_OPERAND_SOURCE: &str = "
export function i64Arithmetic(): number { let a: i64 = 9007199254740993; let b: i64 = 1; return (a + b) | 0; }
export function i64Direct(): number { let a: i64 = 9007199254740993; return a | 0; }
export function u64Arithmetic(): number { let a: u64 = 9007199254740993; let b: u64 = 1; return (a + b) | 0; }
export function numberArithmetic(): number { let a: number = 9007199254740993; let b: number = 1; return (a + b) | 0; }
export function f32Fraction(): number { let a: f32 = 1.9; return a | 0; }
export function f32Wraps(): number { let a: f32 = 4294967296; return a | 0; }
export function f32Arithmetic(): number { let a: f32 = 9007199254740993; let b: f32 = 1; return (a + b) | 0; }
export function optionalOperand(v: number | undefined): number { if (v === undefined) { return -1; } return v | 0; }
";

#[test]
fn a_bitwise_operand_is_rounded_to_f64_for_every_numeric_representation() {
    run_checks(
        "rd36_typed_operand",
        TYPED_OPERAND_SOURCE,
        r"    assert_eq!(rd36_typed_operand::i64Arithmetic(&ctx), 0.0_f64);
    assert_eq!(rd36_typed_operand::i64Direct(&ctx), 0.0_f64);
    assert_eq!(rd36_typed_operand::u64Arithmetic(&ctx), 0.0_f64);
    assert_eq!(rd36_typed_operand::numberArithmetic(&ctx), 0.0_f64);
    assert_eq!(rd36_typed_operand::f32Fraction(&ctx), 1.0_f64);
    assert_eq!(rd36_typed_operand::f32Wraps(&ctx), 0.0_f64);
    assert_eq!(rd36_typed_operand::f32Arithmetic(&ctx), 0.0_f64);
    assert_eq!(
        rd36_typed_operand::optionalOperand(&ctx, ::core::option::Option::None),
        -1.0_f64
    );
    assert_eq!(
        rd36_typed_operand::optionalOperand(
            &ctx,
            ::core::option::Option::Some(4294967296.0_f64)
        ),
        0.0_f64
    );
    assert_eq!(
        rd36_typed_operand::optionalOperand(&ctx, ::core::option::Option::Some(1.9_f64)),
        1.0_f64
    );
",
    );
}

const TO_INT32_TABLE_SOURCE: &str = "
export function bigDirect(): number { return 9007199254740993 | 0; }
export function bigSum(): number { return (9007199254740993 + 1) | 0; }
export function minusOne(): number { return -1 | 0; }
export function fractionPositive(): number { return 1.9 | 0; }
export function fractionNegative(): number { return -1.9 | 0; }
export function notANumber(): number { let a: number = 1e400; let b: number = 1e400; return (a - b) | 0; }
export function positiveInfinity(): number { let a: number = 1e400; return a | 0; }
export function twoTo32(): number { return 4294967296 | 0; }
export function twoTo31(): number { return 2147483648 | 0; }
export function belowInt32Min(): number { return -2147483649 | 0; }
export function shiftedToSignBit(): number { return 1 << 31; }
export function shiftCountWraps(): number { return 1 << 32; }
export function bitAnd(): number { return 5 & 3; }
export function bitXor(): number { return 5 ^ 3; }
export function bitNot(): number { return ~0.5; }
export function shiftedRight(): number { return -8 >> 1; }
";

#[test]
fn the_to_int32_table_matches_javascript() {
    run_checks(
        "rd36_to_int32_table",
        TO_INT32_TABLE_SOURCE,
        r"    assert_eq!(rd36_to_int32_table::bigDirect(&ctx), 0.0_f64);
    assert_eq!(rd36_to_int32_table::bigSum(&ctx), 0.0_f64);
    assert_eq!(rd36_to_int32_table::minusOne(&ctx), -1.0_f64);
    assert_eq!(rd36_to_int32_table::fractionPositive(&ctx), 1.0_f64);
    assert_eq!(rd36_to_int32_table::fractionNegative(&ctx), -1.0_f64);
    assert_eq!(rd36_to_int32_table::notANumber(&ctx), 0.0_f64);
    assert_eq!(rd36_to_int32_table::positiveInfinity(&ctx), 0.0_f64);
    assert_eq!(rd36_to_int32_table::twoTo32(&ctx), 0.0_f64);
    assert_eq!(rd36_to_int32_table::twoTo31(&ctx), -2147483648.0_f64);
    assert_eq!(rd36_to_int32_table::belowInt32Min(&ctx), 2147483647.0_f64);
    assert_eq!(rd36_to_int32_table::shiftedToSignBit(&ctx), -2147483648.0_f64);
    assert_eq!(rd36_to_int32_table::shiftCountWraps(&ctx), 1.0_f64);
    assert_eq!(rd36_to_int32_table::bitAnd(&ctx), 1.0_f64);
    assert_eq!(rd36_to_int32_table::bitXor(&ctx), 6.0_f64);
    assert_eq!(rd36_to_int32_table::bitNot(&ctx), -1.0_f64);
    assert_eq!(rd36_to_int32_table::shiftedRight(&ctx), -4.0_f64);
",
    );
}

const CONSTANT_ARITHMETIC_SOURCE: &str = "
export function onePlusTwo(): number { return 1 + 2; }
export function smallAdd(): number { let x: i64 = 5; return x + 1; }
export function smallMod(): number { let x: i64 = 5; return x % 2; }
export function maxPlus(): number { let x: i64 = 9223372036854775807; return x + 1; }
export function maxTimes(): number { let x: i64 = 9223372036854775807; return x * 2; }
export function minMinus(): number { let x: i64 = -9223372036854775808; return x - 1; }
export function bareMaxPlus(): number { return 9223372036854775807 + 1; }
export function bareMinMinus(): number { return -9223372036854775808 - 1; }
export function u64MaxPlus(): number { let x: u64 = 18446744073709551615; return x + 1; }
export function numberMaxPlus(): number { let x: number = 9223372036854775807; return x + 1; }
export function ternaryMaxPlus(flag: boolean): number { let x: i64 = 9223372036854775807; return flag ? x + 1 : 2.5; }
";

#[test]
fn constant_arithmetic_on_number_operands_is_evaluated_in_f64() {
    run_checks(
        "rd36_constant_arithmetic",
        CONSTANT_ARITHMETIC_SOURCE,
        r"    assert_eq!(rd36_constant_arithmetic::onePlusTwo(&ctx), 3.0_f64);
    assert_eq!(rd36_constant_arithmetic::smallAdd(&ctx), 6.0_f64);
    assert_eq!(rd36_constant_arithmetic::smallMod(&ctx), 1.0_f64);
    assert_eq!(
        rd36_constant_arithmetic::maxPlus(&ctx),
        9223372036854775808.0_f64
    );
    assert_eq!(
        rd36_constant_arithmetic::maxTimes(&ctx),
        18446744073709551616.0_f64
    );
    assert_eq!(
        rd36_constant_arithmetic::minMinus(&ctx),
        -9223372036854775808.0_f64
    );
    assert_eq!(
        rd36_constant_arithmetic::bareMaxPlus(&ctx),
        9223372036854775808.0_f64
    );
    assert_eq!(
        rd36_constant_arithmetic::bareMinMinus(&ctx),
        -9223372036854775808.0_f64
    );
    assert_eq!(
        rd36_constant_arithmetic::u64MaxPlus(&ctx),
        18446744073709551616.0_f64
    );
    assert_eq!(
        rd36_constant_arithmetic::numberMaxPlus(&ctx),
        9223372036854775808.0_f64
    );
    assert_eq!(
        rd36_constant_arithmetic::ternaryMaxPlus(&ctx, true),
        9223372036854775808.0_f64
    );
    assert_eq!(
        rd36_constant_arithmetic::ternaryMaxPlus(&ctx, false),
        2.5_f64
    );
",
    );
}

const NEGATIVE_CASE_SOURCE: &str = "
export function negI64(): number { const x: i64 = -1; switch (x) { case -1: return 1; default: return 0; } }
export function negNumber(): number { const x: number = -1; switch (x) { case -1: return 1; default: return 0; } }
export function negZeroI64(): number { const x: i64 = -0; switch (x) { case -0: return 1; default: return 0; } }
export function negZeroNumber(): number { const x: number = -0; switch (x) { case -0: return 1; default: return 0; } }
export function int32Min(): number { const x: i64 = -2147483648; switch (x) { case -2147483648: return 1; default: return 0; } }
export function positiveCases(): number { const x: i64 = 2; switch (x) { case 1: return 1; case 2: return 2; default: return 0; } }
export function numberCases(): number { const x: number = -2; switch (x) { case -3: return 1; case -2: return 2; default: return 0; } }
export function missReturnsDefault(): number { const x: i64 = 7; switch (x) { case -1: return 1; default: return 0; } }
";

#[test]
fn a_negative_switch_case_value_reaches_its_arm() {
    run_checks(
        "rd36_negative_case",
        NEGATIVE_CASE_SOURCE,
        r"    assert_eq!(rd36_negative_case::negI64(&ctx), 1.0_f64);
    assert_eq!(rd36_negative_case::negNumber(&ctx), 1.0_f64);
    assert_eq!(rd36_negative_case::negZeroI64(&ctx), 1.0_f64);
    assert_eq!(rd36_negative_case::negZeroNumber(&ctx), 1.0_f64);
    assert_eq!(rd36_negative_case::int32Min(&ctx), 1.0_f64);
    assert_eq!(rd36_negative_case::positiveCases(&ctx), 2.0_f64);
    assert_eq!(rd36_negative_case::numberCases(&ctx), 2.0_f64);
    assert_eq!(rd36_negative_case::missReturnsDefault(&ctx), 0.0_f64);
",
    );
}
