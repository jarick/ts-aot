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

const F64_PARENTHESIS_SOURCE: &str = "
export function addMul(): number { let a: i64 = 2; let b: i64 = 3; let c: i64 = 4; return (a + b) * c; }
export function addDiv(): number { let a: i64 = 2; let b: i64 = 3; let c: i64 = 4; return (a + b) / c; }
export function subMul(): number { let a: i64 = 2; let b: i64 = 3; let c: i64 = 4; return (a - b) * c; }
export function mulAdd(): number { let a: i64 = 2; let b: i64 = 3; let c: i64 = 4; return c * (a + b); }
export function addMod(): number { let a: i64 = 2; let b: i64 = 3; let c: i64 = 4; return (a + b) % c; }
export function addMulAdd(): number { let a: i64 = 2; let b: i64 = 3; let c: i64 = 4; let d: i64 = 5; return (a + b) * (c + d); }
export function addMulBitOr(): number { let a: i64 = 2; let b: i64 = 3; let c: i64 = 4; return ((a + b) * c) | 0; }
export function addMulSub(): number { let a: i64 = 2; let b: i64 = 3; let c: i64 = 4; let d: i64 = 5; return ((a + b) * c) - d; }
export function addMulDiv(): number { let a: i64 = 2; let b: i64 = 3; let c: i64 = 4; let d: i64 = 5; return ((a + b) * c) / d; }
export function divAdd(): number { let a: i64 = 2; let b: i64 = 3; let c: i64 = 4; return a / (b + c); }
export function negAddMul(): number { let a: i64 = 2; let b: i64 = 3; let c: i64 = 4; return -(a + b) * c; }
export function subSub(): number { let a: i64 = 2; let b: i64 = 3; let c: i64 = 4; return a - (b - c); }
export function addMulSubDiv(): number { let a: i64 = 2; let b: i64 = 3; let c: i64 = 4; let d: i64 = 5; let e: i64 = 6; return (a + b) * (c - d) / e; }
export function addMulAddMul(): number { let a: i64 = 2; let b: i64 = 3; let c: i64 = 4; let d: i64 = 5; let e: i64 = 6; return ((a + b) * c + d) * e; }
";

#[test]
fn a_re_emitted_float_expression_keeps_the_operand_parentheses() {
    run_checks(
        "rd37_f64paren",
        F64_PARENTHESIS_SOURCE,
        r"    assert_eq!(rd37_f64paren::addMul(&ctx), 20.0_f64);
    assert_eq!(rd37_f64paren::addDiv(&ctx), 1.25_f64);
    assert_eq!(rd37_f64paren::subMul(&ctx), -4.0_f64);
    assert_eq!(rd37_f64paren::mulAdd(&ctx), 20.0_f64);
    assert_eq!(rd37_f64paren::addMod(&ctx), 1.0_f64);
    assert_eq!(rd37_f64paren::addMulAdd(&ctx), 45.0_f64);
    assert_eq!(rd37_f64paren::addMulBitOr(&ctx), 20.0_f64);
    assert_eq!(rd37_f64paren::addMulSub(&ctx), 15.0_f64);
    assert_eq!(rd37_f64paren::addMulDiv(&ctx), 4.0_f64);
    assert_eq!(rd37_f64paren::divAdd(&ctx), 0.2857142857142857_f64);
    assert_eq!(rd37_f64paren::negAddMul(&ctx), -20.0_f64);
    assert_eq!(rd37_f64paren::subSub(&ctx), 3.0_f64);
    assert_eq!(rd37_f64paren::addMulSubDiv(&ctx), -0.8333333333333334_f64);
    assert_eq!(rd37_f64paren::addMulAddMul(&ctx), 150.0_f64);
",
    );
}

const I64_ARITHMETIC_SOURCE: &str = "
export function id(x: i64): i64 { return x; }
export function cmp(a: i64, b: i64, c: i64): boolean { return (a + b) < c; }
export function subCmp(a: i64, b: i64, c: i64): boolean { return (a - b) < c; }
export function tern(flag: boolean, a: i64, b: i64): i64 { return flag ? a + b : 0; }
export function inc(x: i64): i64 { x += 1; return x; }
export function letAdd(a: i64, b: i64): i64 { let c: i64 = a + b; return c; }
export function strCat(a: i64, b: i64): string { return \"\" + (a + b); }
export function arr(a: i64, b: i64): i64[] { return [a + b]; }
export function callId(a: i64, b: i64): i64 { return id(a + b); }
export function maxAddI64(): i64 { let a: i64 = 9223372036854775807; let b: i64 = 1; return a + b; }
export function minSubI64(): i64 { let a: i64 = -9223372036854775808; let b: i64 = 1; return a - b; }
export function maxAddU64(): u64 { let a: u64 = 18446744073709551615; let b: u64 = 1; return a + b; }
export function bigMulI64(): i64 { let a: i64 = 4294967296; let b: i64 = 4294967296; return a * b; }
export function maxPlus(): number { let a: i64 = 9223372036854775807; let b: i64 = 1; return a + b; }
export function minMinus(): number { let a: i64 = -9223372036854775808; let b: i64 = 1; return a - b; }
export function u64MaxPlus(): number { let a: u64 = 18446744073709551615; let b: u64 = 1; return a + b; }
export function bigMul(): number { let a: i64 = 4294967296; let b: i64 = 4294967296; return a * b; }
export function smallAdd(): number { let x: i64 = 5; return x + 1; }
export function smallMod(): number { let x: i64 = 5; return x % 2; }
export function plusConstants(): number { return 1 + 2; }
";

#[test]
fn integer_arithmetic_is_computed_in_the_javascript_number_domain() {
    run_checks(
        "rd37_i64arith",
        I64_ARITHMETIC_SOURCE,
        r#"    assert_eq!(rd37_i64arith::cmp(&ctx, 1, 2, 4), true);
    assert_eq!(rd37_i64arith::cmp(&ctx, 9, 9, 4), false);
    assert_eq!(rd37_i64arith::cmp(&ctx, 2147483647, 0, 4), false);
    assert_eq!(rd37_i64arith::subCmp(&ctx, 1, 9, 4), true);
    assert_eq!(rd37_i64arith::tern(&ctx, true, 2, 3), 5);
    assert_eq!(rd37_i64arith::tern(&ctx, false, 2, 3), 0);
    assert_eq!(rd37_i64arith::inc(&ctx, 41), 42);
    assert_eq!(rd37_i64arith::letAdd(&ctx, 2, 3), 5);
    assert_eq!(rd37_i64arith::callId(&ctx, 2, 3), 5);
    assert_eq!(rd37_i64arith::arr(&ctx, 2, 3).read(0), 5);
    assert_eq!(
        rd37_i64arith::strCat(&ctx, 2, 3).to_std_string_lossy().to_string(),
        "5"
    );
    assert_eq!(rd37_i64arith::smallAdd(&ctx), 6.0_f64);
    assert_eq!(rd37_i64arith::smallMod(&ctx), 1.0_f64);
    assert_eq!(rd37_i64arith::plusConstants(&ctx), 3.0_f64);
    assert_eq!(rd37_i64arith::maxPlus(&ctx), 9223372036854775808.0_f64);
    assert_eq!(rd37_i64arith::minMinus(&ctx), -9223372036854775808.0_f64);
    assert_eq!(rd37_i64arith::u64MaxPlus(&ctx), 18446744073709551616.0_f64);
    assert_eq!(rd37_i64arith::bigMul(&ctx), 18446744073709551616.0_f64);
"#,
    );
}

const F32_SOURCE: &str = "
export function add(a: f32, b: f32): number { return a + b; }
export function sub(a: f32, b: f32): number { return a - b; }
export function mul(a: f32, b: f32): number { return a * b; }
export function div(a: f32, b: f32): number { return a / b; }
export function rem(a: f32, b: f32): number { return a % b; }
export function bare(a: f32): number { return a; }
export function neg(a: f32): number { return -a; }
export function localAdd(): number { let a: f32 = 1.5; let b: f32 = 2.5; return a + b; }
";

#[test]
fn f32_arithmetic_returned_as_number_casts_to_f64() {
    run_checks(
        "rd37_f32arith",
        F32_SOURCE,
        r"    assert_eq!(rd37_f32arith::add(&ctx, 1.5, 2.5), 4.0_f64);
    assert_eq!(rd37_f32arith::sub(&ctx, 5.0, 2.0), 3.0_f64);
    assert_eq!(rd37_f32arith::mul(&ctx, 1.5, 2.0), 3.0_f64);
    assert_eq!(rd37_f32arith::div(&ctx, 3.0, 2.0), 1.5_f64);
    assert_eq!(rd37_f32arith::rem(&ctx, 7.0, 4.0), 3.0_f64);
    assert_eq!(rd37_f32arith::bare(&ctx, 1.5), 1.5_f64);
    assert_eq!(rd37_f32arith::neg(&ctx, 1.5), -1.5_f64);
    assert_eq!(rd37_f32arith::localAdd(&ctx), 4.0_f64);
",
    );
}

const SWITCH_SOURCE: &str = "
export function swFloat(x: number): number { switch (x) { case 1.5: return 1; default: return 0; } }
export function swNegFloat(x: number): number { switch (x) { case -1.5: return 1; default: return 0; } }
export function swExpr(x: number): number { switch (x) { case 1 - 2: return 1; default: return 0; } }
export function swMul(x: number): number { switch (x) { case 2 * 3: return 1; default: return 0; } }
export function swDivExact(x: number): number { switch (x) { case 4 / 2: return 1; default: return 0; } }
export function swDivFrac(x: number): number { switch (x) { case 1 / 2: return 1; default: return 0; } }
export function swInt(x: number): number { switch (x) { case 1: return 1; case 2: return 2; default: return 0; } }
export function swStr(x: string): number { switch (x) { case \"a\": return 1; default: return 0; } }
export function swI64(x: i64): number { switch (x) { case 1: return 1; case 2: return 2; default: return 0; } }
export function swI64Float(x: i64): number { switch (x) { case 1.5: return 1; default: return 0; } }
";

#[test]
fn float_and_constant_switch_case_values_reach_their_arms() {
    run_checks(
        "rd37_switch",
        SWITCH_SOURCE,
        r#"    assert_eq!(rd37_switch::swFloat(&ctx, 1.5), 1.0_f64);
    assert_eq!(rd37_switch::swFloat(&ctx, 2.5), 0.0_f64);
    assert_eq!(rd37_switch::swNegFloat(&ctx, -1.5), 1.0_f64);
    assert_eq!(rd37_switch::swNegFloat(&ctx, 1.5), 0.0_f64);
    assert_eq!(rd37_switch::swExpr(&ctx, -1.0), 1.0_f64);
    assert_eq!(rd37_switch::swExpr(&ctx, 1.0), 0.0_f64);
    assert_eq!(rd37_switch::swMul(&ctx, 6.0), 1.0_f64);
    assert_eq!(rd37_switch::swMul(&ctx, 5.0), 0.0_f64);
    assert_eq!(rd37_switch::swDivExact(&ctx, 2.0), 1.0_f64);
    assert_eq!(rd37_switch::swDivExact(&ctx, 1.0), 0.0_f64);
    assert_eq!(rd37_switch::swDivFrac(&ctx, 0.5), 1.0_f64);
    assert_eq!(rd37_switch::swDivFrac(&ctx, 1.0), 0.0_f64);
    assert_eq!(rd37_switch::swInt(&ctx, 1.0), 1.0_f64);
    assert_eq!(rd37_switch::swInt(&ctx, 2.0), 2.0_f64);
    assert_eq!(rd37_switch::swInt(&ctx, 3.0), 0.0_f64);
    assert_eq!(
        rd37_switch::swStr(&ctx, ts_aot_runtime::JsString::from("a")),
        1.0_f64
    );
    assert_eq!(
        rd37_switch::swStr(&ctx, ts_aot_runtime::JsString::from("b")),
        0.0_f64
    );
    assert_eq!(rd37_switch::swI64(&ctx, 1), 1.0_f64);
    assert_eq!(rd37_switch::swI64(&ctx, 2), 2.0_f64);
    assert_eq!(rd37_switch::swI64Float(&ctx, 1), 0.0_f64);
"#,
    );
}

const UNSIGNED_RIGHT_SHIFT_SOURCE: &str = "
export function zeroCount(): number { return -1 >>> 0; }
export function oneCount(): number { return -1 >>> 1; }
export function wrappingBase(): number { return 2147483648 >>> 0; }
export function negativeBase(): number { return -2147483649 >>> 0; }
export function maskedBy32(): number { return 1 >>> 32; }
export function maskedBy33(): number { return 1 >>> 33; }
export function fractional(): number { return 1.9 >>> 0; }
export function notANumber(): number { return (0 / 0) >>> 0; }
export function infinity(): number { return (1 / 0) >>> 0; }
export function fractionalCount(): number { return (-1) >>> 0.9; }
export function variable(a: number, b: number): number { return a >>> b; }
export function compound(): number { let x: number = -8; x >>>= 2; return x; }
export function i64Operand(x: i64, y: i64): number { return x >>> y; }
export function u64Operand(x: u64, y: u64): number { return x >>> y; }
export function f32Operand(x: f32, y: f32): number { return x >>> y; }
export function argument(a: number, b: number): number { return id(a >>> b); }
export function condition(a: number, b: number): number { if ((a >>> b) > 0) { return a >>> b; } return 0; }
export function arrayLiteral(a: number, b: number): number { const arr: number[] = [a >>> b]; return arr[0]; }
export function closure(a: number, b: number): number { const f = (): number => a >>> b; return f(); }
export function* generator(a: number, b: number): Generator<number> { yield a >>> b; }
export function generatorBody(a: number, b: number): number { const it = generator(a, b); const first = it.next(); return first.value ?? -1; }
function id(x: number): number { return x; }
";

#[test]
fn unsigned_right_shift_lowers_and_computes_the_javascript_value() {
    let out = compile(UNSIGNED_RIGHT_SHIFT_SOURCE);
    assert!(
        !out.has_errors(),
        "`>>>` must lower instead of being refused; got {:?}",
        out.diagnostics
    );
    assert!(
        !out.diagnostics.iter().any(
            |d| (d.code.as_str() == "P0005" || d.code.as_str() == "E0500")
                && d.message.contains(">>>")
        ),
        "no diagnostic may still name `>>>` as unsupported; got {:?}",
        out.diagnostics
    );
    run_checks(
        "rd37_usr",
        UNSIGNED_RIGHT_SHIFT_SOURCE,
        r"    assert_eq!(rd37_usr::zeroCount(&ctx), 4294967295.0_f64);
    assert_eq!(rd37_usr::oneCount(&ctx), 2147483647.0_f64);
    assert_eq!(rd37_usr::wrappingBase(&ctx), 2147483648.0_f64);
    assert_eq!(rd37_usr::negativeBase(&ctx), 2147483647.0_f64);
    assert_eq!(rd37_usr::maskedBy32(&ctx), 1.0_f64);
    assert_eq!(rd37_usr::maskedBy33(&ctx), 0.0_f64);
    assert_eq!(rd37_usr::fractional(&ctx), 1.0_f64);
    assert_eq!(rd37_usr::notANumber(&ctx), 0.0_f64);
    assert_eq!(rd37_usr::infinity(&ctx), 0.0_f64);
    assert_eq!(rd37_usr::fractionalCount(&ctx), 4294967295.0_f64);
    assert_eq!(rd37_usr::variable(&ctx, -5.0, 1.0), 2147483645.0_f64);
    assert_eq!(rd37_usr::compound(&ctx), 1073741822.0_f64);
    assert_eq!(rd37_usr::i64Operand(&ctx, -1, 1), 2147483647.0_f64);
    assert_eq!(rd37_usr::u64Operand(&ctx, 4294967295, 1), 2147483647.0_f64);
    assert_eq!(rd37_usr::f32Operand(&ctx, -1.0_f32, 1.0_f32), 2147483647.0_f64);
    assert_eq!(rd37_usr::argument(&ctx, -5.0, 1.0), 2147483645.0_f64);
    assert_eq!(rd37_usr::condition(&ctx, -5.0, 1.0), 2147483645.0_f64);
    assert_eq!(rd37_usr::arrayLiteral(&ctx, -5.0, 1.0), 2147483645.0_f64);
    assert_eq!(rd37_usr::closure(&ctx, -5.0, 1.0), 2147483645.0_f64);
    assert_eq!(rd37_usr::generatorBody(&ctx, -5.0, 1.0), 2147483645.0_f64);
",
    );
}

#[test]
fn a_discarded_unsigned_right_shift_still_lowers() {
    let source = "export function f(x: i64): number { let y: i64 = x; y >>> 0; return y; }";
    let out = compile(source);
    assert!(
        !out.has_errors(),
        "a discarded `>>>` must lower instead of being refused; got {:?}",
        out.diagnostics
    );
    run_checks(
        "rd37_usr_stmt",
        source,
        r"    assert_eq!(rd37_usr_stmt::f(&ctx, -1), -1.0_f64);
",
    );
}

const EXPONENTIATION_SOURCE: &str = "
export function integerPower(): number { return 2 ** 3; }
export function squareRoot(): number { return 2 ** 0.5; }
export function negativeBase(): number { return (-2) ** 3; }
export function rightAssociative(): number { return 2 ** 3 ** 2; }
export function leftAssociative(): number { return (2 ** 3) ** 2; }
export function zeroToZero(): number { return 0 ** 0; }
export function negativeBaseEven(): number { return (-2) ** 2; }
export function negativeBaseFractional(): number { return (-8) ** (1 / 3); }
export function unsafeInteger(): number { return 2 ** 53; }
export function negativeOneToInfinity(): number { return (-1) ** (1 / 0); }
export function oneToInfinity(): number { return 1 ** (1 / 0); }
export function notANumberToZero(): number { return (0 / 0) ** 0; }
export function infinityToZero(): number { return (1 / 0) ** 0; }
export function negativeZeroCubed(): number { return 1 / ((-0) ** 3); }
export function underflow(): number { return 2 ** -1075; }
export function variable(a: number, b: number): number { return a ** b; }
export function i64Operand(x: i64, y: i64): number { return x ** y; }
export function u64Operand(x: u64, y: u64): number { return x ** y; }
export function f32Operand(x: f32, y: f32): number { return x ** y; }
export function compound(): number { let x: number = 2; x **= 3; return x; }
export function argument(a: number, b: number): number { return id(a ** b); }
export function condition(a: number, b: number): number { if ((a ** b) > 1) { return a ** b; } return 0; }
export function arrayLiteral(a: number, b: number): number { const arr: number[] = [a ** b]; return arr[0]; }
export function bigintPower(): bigint { return 2n ** 3n; }
export function bigintNegativeBase(): bigint { return (-2n) ** 3n; }
function id(x: number): number { return x; }
";

#[test]
fn exponentiation_lowers_and_computes_the_javascript_value() {
    let out = compile(EXPONENTIATION_SOURCE);
    assert!(
        !out.has_errors(),
        "`**` must lower instead of being refused; got {:?}",
        out.diagnostics
    );
    assert!(
        !out.diagnostics.iter().any(
            |d| (d.code.as_str() == "P0005" || d.code.as_str() == "E0500")
                && d.message.contains("**")
        ),
        "no diagnostic may still name `**` as unsupported; got {:?}",
        out.diagnostics
    );
    run_checks(
        "rd37_exp",
        EXPONENTIATION_SOURCE,
        r#"    assert_eq!(rd37_exp::integerPower(&ctx), 8.0_f64);
    assert_eq!(rd37_exp::squareRoot(&ctx), 1.4142135623730951_f64);
    assert_eq!(rd37_exp::negativeBase(&ctx), -8.0_f64);
    assert_eq!(rd37_exp::rightAssociative(&ctx), 512.0_f64);
    assert_eq!(rd37_exp::leftAssociative(&ctx), 64.0_f64);
    assert_eq!(rd37_exp::zeroToZero(&ctx), 1.0_f64);
    assert_eq!(rd37_exp::negativeBaseEven(&ctx), 4.0_f64);
    assert!(rd37_exp::negativeBaseFractional(&ctx).is_nan());
    assert_eq!(rd37_exp::unsafeInteger(&ctx), 9007199254740992.0_f64);
    assert!(rd37_exp::negativeOneToInfinity(&ctx).is_nan());
    assert!(rd37_exp::oneToInfinity(&ctx).is_nan());
    assert_eq!(rd37_exp::notANumberToZero(&ctx), 1.0_f64);
    assert_eq!(rd37_exp::infinityToZero(&ctx), 1.0_f64);
    assert_eq!(rd37_exp::negativeZeroCubed(&ctx), f64::NEG_INFINITY);
    assert_eq!(rd37_exp::underflow(&ctx), 0.0_f64);
    assert_eq!(rd37_exp::variable(&ctx, 3.0, 4.0), 81.0_f64);
    assert_eq!(rd37_exp::i64Operand(&ctx, 2, 10), 1024.0_f64);
    assert_eq!(rd37_exp::u64Operand(&ctx, 2, 10), 1024.0_f64);
    assert_eq!(rd37_exp::f32Operand(&ctx, 3.0_f32, 4.0_f32), 81.0_f64);
    assert_eq!(rd37_exp::compound(&ctx), 8.0_f64);
    assert_eq!(rd37_exp::argument(&ctx, 3.0, 4.0), 81.0_f64);
    assert_eq!(rd37_exp::condition(&ctx, 2.0, 3.0), 8.0_f64);
    assert_eq!(rd37_exp::arrayLiteral(&ctx, 2.0, 3.0), 8.0_f64);
    assert_eq!(
        ts_aot_runtime::__ts_aot_bigint_to_string(&rd37_exp::bigintPower(&ctx), None),
        "8"
    );
    assert_eq!(
        ts_aot_runtime::__ts_aot_bigint_to_string(&rd37_exp::bigintNegativeBase(&ctx), None),
        "-8"
    );
"#,
    );
}

#[test]
fn unary_minus_before_exponentiation_stays_a_parse_error() {
    let out = compile("export function f(): number { return -2 ** 2; }");
    assert!(
        out.has_errors(),
        "JavaScript makes `-2 ** 2` a syntax error; got {:?}",
        out.diagnostics
    );
    assert!(
        out.diagnostics.errors().any(|d| d.code.as_str() == "E0200"),
        "the source must stay a parse error instead of computing 4; got {:?}",
        out.diagnostics
    );
    assert!(
        out.rust_source.is_none(),
        "a parse error must not emit an artifact; got:\n{:?}",
        out.rust_source
    );
}

#[test]
fn exponentiation_refuses_a_mixed_bigint_and_number_operand() {
    let out = compile("export function f(): number { return 2 ** 3n; }");
    assert!(
        out.diagnostics
            .errors()
            .any(|d| d.code.as_str() == "E0406" && d.message.contains("**")),
        "`2 ** 3n` throws a TypeError in JavaScript, so it must be refused; got {:?}",
        out.diagnostics
    );
    assert!(
        out.rust_source.is_none(),
        "a refused mixed `**` must not emit an artifact; got:\n{:?}",
        out.rust_source
    );
}
