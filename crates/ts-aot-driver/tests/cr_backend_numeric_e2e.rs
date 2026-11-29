use std::fmt::Write as _;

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

fn rust_for(source: &str) -> String {
    let out = compile(source);
    assert!(
        !out.has_errors(),
        "must compile through the full pipeline; got {:?}",
        out.diagnostics
    );
    out.rust_source
        .expect("emit-rust must populate rust_source")
}

fn run(package: &str, source: &str, checks: &str) {
    let rust = rust_for(source);
    let main = format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\nstruct NoHost;\nimpl Host for NoHost {{}}\n\n\
         fn main() {{\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n{checks}\n    println!(\"ok\");\n}}\n"
    );
    let stdout = run_generated_crate(package, &rust, &main);
    assert!(stdout.contains("ok"), "got stdout:\n{stdout}");
}

fn f64_literal(value: f64) -> String {
    if value.is_infinite() {
        if value.is_sign_negative() {
            "f64::NEG_INFINITY".to_owned()
        } else {
            "f64::INFINITY".to_owned()
        }
    } else {
        format!("{value}_f64")
    }
}

fn check_f64(checks: &mut String, call: &str, expected: f64) {
    if expected.is_nan() {
        let _ = writeln!(checks, "    assert!(({call}).is_nan());");
    } else {
        let _ = writeln!(
            checks,
            "    assert_eq!(({call}).to_bits(), ({}).to_bits());",
            f64_literal(expected)
        );
    }
}

const BITWISE_DIVISION: &str = "
export function andHalves(): number { return (3 & 1) / 2; }
export function orHalves(): number { return (3 | 0) / 2; }
export function orBy(d: number): number { return (3 | 0) / d; }
export function orByZero(): number { return (3 | 0) / 0; }
export function orByNegZero(): number { return (3 | 0) / -0; }
export function zeroByZero(): number { return (0 | 0) / 0; }
export function negativeOrByZero(): number { return (-3 | 0) / 0; }
export function xorBy(d: number): number { return (7 ^ 3) / d; }
export function shlBy(d: number): number { return (3 << 1) / d; }
export function shrBy(d: number): number { return (3 >> 1) / d; }
export function peerDiv(x: i8): number { return (200 | 0) / x; }
";

#[test]
fn a_bitwise_division_is_always_a_javascript_number() {
    let mut checks = String::new();
    check_f64(&mut checks, "bitwise_division::andHalves(&ctx)", 0.5);
    check_f64(&mut checks, "bitwise_division::orHalves(&ctx)", 1.5);
    check_f64(&mut checks, "bitwise_division::orBy(&ctx, 2.0)", 1.5);
    check_f64(
        &mut checks,
        "bitwise_division::orBy(&ctx, 0.0)",
        f64::INFINITY,
    );
    check_f64(
        &mut checks,
        "bitwise_division::orBy(&ctx, -0.0)",
        f64::NEG_INFINITY,
    );
    check_f64(&mut checks, "bitwise_division::orBy(&ctx, -4.0)", -0.75);
    check_f64(
        &mut checks,
        "bitwise_division::orByZero(&ctx)",
        f64::INFINITY,
    );
    check_f64(
        &mut checks,
        "bitwise_division::orByNegZero(&ctx)",
        f64::NEG_INFINITY,
    );
    check_f64(&mut checks, "bitwise_division::zeroByZero(&ctx)", f64::NAN);
    check_f64(
        &mut checks,
        "bitwise_division::negativeOrByZero(&ctx)",
        f64::NEG_INFINITY,
    );
    check_f64(&mut checks, "bitwise_division::xorBy(&ctx, 8.0)", 0.5);
    check_f64(&mut checks, "bitwise_division::shlBy(&ctx, 8.0)", 0.75);
    check_f64(&mut checks, "bitwise_division::shrBy(&ctx, 8.0)", 0.125);
    check_f64(&mut checks, "bitwise_division::peerDiv(&ctx, 4i8)", 50.0);
    check_f64(&mut checks, "bitwise_division::peerDiv(&ctx, -2i8)", -100.0);
    run("bitwise_division", BITWISE_DIVISION, &checks);
}

const PLAIN_DIVISION: &str = "
export function halves(): number { return 7 / 2; }
export function negHalves(): number { return -7 / 2; }
export function thirds(): number { return 1 / 3; }
export function byZero(): number { return 1 / 0; }
export function byNegZero(): number { return 1 / -0; }
export function zeroByZero(): number { return 0 / 0; }
export function negByZero(): number { return -1 / 0; }
export function by(d: number): number { return 7 / d; }
export function huge(): number { return 1e300 / 2; }
export function scaled(c: number): number { return (7 / 2) * c; }
export function subOne(): number { return 7 / 2 - 1; }
export function bigger(c: number): boolean { return (7 / 2) > c; }
export function runtimeByZero(d: number): number { return d / 0; }
";

#[test]
fn a_division_of_plain_integers_is_a_javascript_number() {
    let mut checks = String::new();
    check_f64(&mut checks, "plain_division::halves(&ctx)", 3.5);
    check_f64(&mut checks, "plain_division::negHalves(&ctx)", -3.5);
    check_f64(&mut checks, "plain_division::thirds(&ctx)", 1.0 / 3.0);
    check_f64(&mut checks, "plain_division::byZero(&ctx)", f64::INFINITY);
    check_f64(
        &mut checks,
        "plain_division::byNegZero(&ctx)",
        f64::NEG_INFINITY,
    );
    check_f64(&mut checks, "plain_division::zeroByZero(&ctx)", f64::NAN);
    check_f64(
        &mut checks,
        "plain_division::negByZero(&ctx)",
        f64::NEG_INFINITY,
    );
    check_f64(&mut checks, "plain_division::by(&ctx, 8.0)", 0.875);
    check_f64(&mut checks, "plain_division::huge(&ctx)", 5e299);
    check_f64(&mut checks, "plain_division::scaled(&ctx, 2.0)", 7.0);
    check_f64(&mut checks, "plain_division::subOne(&ctx)", 2.5);
    let _ = writeln!(
        checks,
        "    assert!(plain_division::bigger(&ctx, 3.0));\n    \
         assert!(!plain_division::bigger(&ctx, 4.0));"
    );
    check_f64(
        &mut checks,
        "plain_division::runtimeByZero(&ctx, 5.0)",
        f64::INFINITY,
    );
    check_f64(
        &mut checks,
        "plain_division::runtimeByZero(&ctx, -5.0)",
        f64::NEG_INFINITY,
    );
    run("plain_division", PLAIN_DIVISION, &checks);
}

const DIVISION_PARENT: &str = "
export function scaled(c: i64): number { return (7 / 2) * c; }
export function added(c: i64): number { return (7 / 2) + c; }
export function summed(c: i64): number { return (7 / 2) / c; }
export function bitwiseScaled(c: i64): number { return ((3 | 0) / 2) * c; }
";

#[test]
fn a_division_reports_the_type_of_the_emitted_value_to_its_parent() {
    let mut checks = String::new();
    check_f64(&mut checks, "division_parent::scaled(&ctx, 2i64)", 7.0);
    check_f64(&mut checks, "division_parent::added(&ctx, 2i64)", 5.5);
    check_f64(&mut checks, "division_parent::summed(&ctx, 2i64)", 1.75);
    check_f64(
        &mut checks,
        "division_parent::bitwiseScaled(&ctx, 2i64)",
        3.0,
    );
    run("division_parent", DIVISION_PARENT, &checks);
}

const INTEGER_ONLY_DIVISION: &str = "
export function bitwiseDiv(d: i64): i64 { return (3 | 0) / d; }
export function plainDiv(d: i64): i64 { return 12 / d; }
export function scaledDown(x: i64): i64 { return x / 1; }
export function dividedByZeroIsPositive(d: i64): boolean { return (3 | 0) / d > 0; }
";

#[test]
fn an_integer_only_division_is_refused_because_the_js_result_is_a_number() {
    let out = compile(INTEGER_ONLY_DIVISION);
    assert!(
        out.has_errors(),
        "an integer-only division must be a hard error; got {:?}",
        out.diagnostics
    );
    assert!(
        out.diagnostics.errors().any(|d| {
            d.code.as_str() == "E0300" && d.message.contains("always produces a JavaScript number")
        }),
        "the refusal must explain that `/` and `%` yield a JavaScript number; got {:?}",
        out.diagnostics
    );
    assert!(
        out.rust_source.is_none(),
        "no Rust may be emitted for an integer-only division; got:\n{:?}",
        out.rust_source
    );
}

const BITWISE_PEER: &str = "
export function widened(x: i8): number { return (200 | 0) + x; }
export function andWidened(x: i8): number { return (200 & 255) * x; }
export function widenedU8(x: u8): number { return (300 | 0) + x; }
";

#[test]
fn a_bitwise_operand_does_not_take_a_narrower_integer_peer() {
    let mut checks = String::new();
    check_f64(&mut checks, "bitwise_peer::widened(&ctx, 1i8)", 201.0);
    check_f64(&mut checks, "bitwise_peer::widened(&ctx, -3i8)", 197.0);
    check_f64(&mut checks, "bitwise_peer::andWidened(&ctx, 1i8)", 200.0);
    check_f64(&mut checks, "bitwise_peer::widenedU8(&ctx, 1u8)", 301.0);
    run("bitwise_peer", BITWISE_PEER, &checks);
}
