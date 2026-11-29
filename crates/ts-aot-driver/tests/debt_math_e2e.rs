use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};
use ts_aot_test_support::run_generated_crate;

fn rust_of(source: &str) -> String {
    let out = compile(source);
    assert!(
        !out.has_errors(),
        "must compile through the full pipeline; got {:?}",
        out.diagnostics
    );
    out.rust_source
        .expect("emit-rust must populate rust_source")
}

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

fn runtime_main(body: &str) -> String {
    let prelude = r#"
use ts_aot_runtime::{Bump, Ctx, Host};

struct NoHost;
impl Host for NoHost {}

fn close(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() <= 1e-12 * expected.abs().max(1.0),
        "expected {expected}, got {actual}"
    );
}

fn main() {
    let host = NoHost;
    let bump = Bump::new();
    let ctx = Ctx { arena: &bump, host: &host };
"#;
    format!("{prelude}{body}    println!(\"ok\");\n}}\n")
}

#[test]
fn math_floor_call_compiles_and_returns_the_node_value() {
    const SOURCE: &str = "export function floorOf(): number { return Math.floor(1.5); }";
    let rust = rust_of(SOURCE);
    let norm: String = rust.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        norm.contains("__tmp0:f64=__ts_aot_math_floor("),
        "the Math.floor temp must be typed f64, not (); got:\n{rust}"
    );
    let stdout = run_generated_crate(
        "debt_math_floor",
        &rust,
        &runtime_main(
            r"
    assert_eq!(debt_math_floor::floorOf(&ctx), 1.0);
",
        ),
    );
    assert!(stdout.contains("ok"), "got stdout:\n{stdout}");
}

#[test]
fn math_max_with_integer_literals_compiles_and_returns_the_node_value() {
    const SOURCE: &str = "export function maxOf(): number { return Math.max(1, 0); }";
    let rust = rust_of(SOURCE);
    let stdout = run_generated_crate(
        "debt_math_max_int",
        &rust,
        &runtime_main(
            r"
    assert_eq!(debt_math_max_int::maxOf(&ctx), 1.0);
",
        ),
    );
    assert!(stdout.contains("ok"), "got stdout:\n{stdout}");
}

#[test]
fn math_min_and_abs_compile_and_return_the_node_values() {
    const SOURCE: &str = "export function minOf(): number { return Math.min(1.5, 2.5); } \
         export function absOf(): number { return Math.abs(-1.5); }";
    let rust = rust_of(SOURCE);
    let stdout = run_generated_crate(
        "debt_math_min_abs",
        &rust,
        &runtime_main(
            r"
    assert_eq!(debt_math_min_abs::minOf(&ctx), 1.5);
    assert_eq!(debt_math_min_abs::absOf(&ctx), 1.5);
",
        ),
    );
    assert!(stdout.contains("ok"), "got stdout:\n{stdout}");
}

#[test]
fn math_bitwise_argument_is_coerced_to_f64() {
    const SOURCE: &str = "export function maxBit(): number { return Math.max(3 & 1, 0); }";
    let rust = rust_of(SOURCE);
    let norm: String = rust.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        norm.contains(")asf64"),
        "a bitwise argument must be cast to f64 before the Math runtime call; got:\n{rust}"
    );
    let stdout = run_generated_crate(
        "debt_math_bitwise",
        &rust,
        &runtime_main(
            r"
    assert_eq!(debt_math_bitwise::maxBit(&ctx), 1.0);
",
        ),
    );
    assert!(stdout.contains("ok"), "got stdout:\n{stdout}");
}

#[test]
fn math_call_result_used_in_a_binary_expression() {
    const SOURCE: &str = "export function plusOne(): number { return Math.floor(1.5) + 1; }";
    let rust = rust_of(SOURCE);
    let stdout = run_generated_crate(
        "debt_math_binary",
        &rust,
        &runtime_main(
            r"
    assert_eq!(debt_math_binary::plusOne(&ctx), 2.0);
",
        ),
    );
    assert!(stdout.contains("ok"), "got stdout:\n{stdout}");
}

#[test]
fn math_call_result_infers_the_local_type() {
    const SOURCE: &str =
        "export function viaLocal(): number { const x = Math.floor(1.5); return x; }";
    let out = compile(SOURCE);
    assert!(
        !out.diagnostics.errors().any(|d| d.code.as_str() == "E0414"),
        "a local initialized from Math.floor must infer f64, not report E0414; got {:?}",
        out.diagnostics
    );
    let rust = rust_of(SOURCE);
    let stdout = run_generated_crate(
        "debt_math_local",
        &rust,
        &runtime_main(
            r"
    assert_eq!(debt_math_local::viaLocal(&ctx), 1.0);
",
        ),
    );
    assert!(stdout.contains("ok"), "got stdout:\n{stdout}");
}

#[test]
fn math_call_with_a_typed_parameter_argument() {
    const SOURCE: &str = "export function floorOf(x: number): number { return Math.floor(x); } \
         export function sqrtOf(x: number): number { return Math.sqrt(x); }";
    let rust = rust_of(SOURCE);
    let stdout = run_generated_crate(
        "debt_math_param",
        &rust,
        &runtime_main(
            r"
    assert_eq!(debt_math_param::floorOf(&ctx, 2.7), 2.0);
    assert!(debt_math_param::sqrtOf(&ctx, -1.0).is_nan());
",
        ),
    );
    assert!(stdout.contains("ok"), "got stdout:\n{stdout}");
}

#[test]
fn math_round_follows_js_half_up_and_negative_zero() {
    const SOURCE: &str = "export function halfNeg(): number { return Math.round(-0.5); } \
         export function halfPos(): number { return Math.round(2.5); } \
         export function halfNegTwo(): number { return Math.round(-2.5); }";
    let rust = rust_of(SOURCE);
    let stdout = run_generated_crate(
        "debt_math_round",
        &rust,
        &runtime_main(
            r"
    assert_eq!(debt_math_round::halfNeg(&ctx).to_bits(), (-0.0f64).to_bits());
    assert_eq!(debt_math_round::halfPos(&ctx), 3.0);
    assert_eq!(debt_math_round::halfNegTwo(&ctx), -2.0);
",
        ),
    );
    assert!(stdout.contains("ok"), "got stdout:\n{stdout}");
}

#[test]
fn math_sign_trunc_and_abs_preserve_the_node_zero_signs() {
    const SOURCE: &str = "export function signNegZero(): number { return Math.sign(-0); } \
         export function truncNeg(): number { return Math.trunc(-0.7); } \
         export function absNegZero(): number { return Math.abs(-0); }";
    let rust = rust_of(SOURCE);
    let stdout = run_generated_crate(
        "debt_math_zero",
        &rust,
        &runtime_main(
            r"
    assert_eq!(debt_math_zero::signNegZero(&ctx).to_bits(), (-0.0f64).to_bits());
    assert_eq!(debt_math_zero::truncNeg(&ctx).to_bits(), (-0.0f64).to_bits());
    assert_eq!(debt_math_zero::absNegZero(&ctx).to_bits(), 0.0f64.to_bits());
",
        ),
    );
    assert!(stdout.contains("ok"), "got stdout:\n{stdout}");
}

#[test]
fn math_max_min_no_args_and_nan_follow_the_node_values() {
    const SOURCE: &str = "export function maxNone(): number { return Math.max(); } \
         export function minNone(): number { return Math.min(); } \
         export function maxNan(): number { return Math.max(Math.pow(-1, 0.5), 1); }";
    let rust = rust_of(SOURCE);
    let stdout = run_generated_crate(
        "debt_math_variadic",
        &rust,
        &runtime_main(
            r"
    assert_eq!(debt_math_variadic::maxNone(&ctx), f64::NEG_INFINITY);
    assert_eq!(debt_math_variadic::minNone(&ctx), f64::INFINITY);
    assert!(debt_math_variadic::maxNan(&ctx).is_nan());
",
        ),
    );
    assert!(stdout.contains("ok"), "got stdout:\n{stdout}");
}

#[test]
fn math_pow_negative_base_fractional_exponent_is_nan() {
    const SOURCE: &str = "export function powNan(): number { return Math.pow(-1, 0.5); }";
    let rust = rust_of(SOURCE);
    let stdout = run_generated_crate(
        "debt_math_pow_nan",
        &rust,
        &runtime_main(
            r"
    assert!(debt_math_pow_nan::powNan(&ctx).is_nan());
",
        ),
    );
    assert!(stdout.contains("ok"), "got stdout:\n{stdout}");
}

#[test]
fn math_hypot_imul_clz32_and_fround_return_the_node_values() {
    const SOURCE: &str = "export function hypotOf(): number { return Math.hypot(3, 4); } \
         export function imulOf(): number { return Math.imul(4294967295, 5); } \
         export function clzOf(): number { return Math.clz32(1); } \
         export function froundOf(): number { return Math.fround(0.1); }";
    let rust = rust_of(SOURCE);
    let stdout = run_generated_crate(
        "debt_math_extra",
        &rust,
        &runtime_main(
            r"
    assert_eq!(debt_math_extra::hypotOf(&ctx), 5.0);
    assert_eq!(debt_math_extra::imulOf(&ctx), -5.0);
    assert_eq!(debt_math_extra::clzOf(&ctx), 31.0);
    assert_eq!(debt_math_extra::froundOf(&ctx).to_bits(), f64::from(0.1f32).to_bits());
    assert_ne!(debt_math_extra::froundOf(&ctx).to_bits(), 0.1f64.to_bits());
",
        ),
    );
    assert!(stdout.contains("ok"), "got stdout:\n{stdout}");
}

#[test]
fn math_constants_return_the_node_values() {
    const SOURCE: &str = "export function pi(): number { return Math.PI; } \
         export function e(): number { return Math.E; } \
         export function ln2(): number { return Math.LN2; } \
         export function sqrt2(): number { return Math.SQRT2; } \
         export function ln10(): number { return Math.LN10; } \
         export function log2e(): number { return Math.LOG2E; } \
         export function log10e(): number { return Math.LOG10E; } \
         export function sqrt1_2(): number { return Math.SQRT1_2; }";
    let rust = rust_of(SOURCE);
    let stdout = run_generated_crate(
        "debt_math_consts",
        &rust,
        &runtime_main(
            r"
    assert_eq!(debt_math_consts::pi(&ctx).to_bits(), std::f64::consts::PI.to_bits());
    assert_eq!(debt_math_consts::e(&ctx).to_bits(), std::f64::consts::E.to_bits());
    assert_eq!(debt_math_consts::ln2(&ctx).to_bits(), std::f64::consts::LN_2.to_bits());
    assert_eq!(debt_math_consts::sqrt2(&ctx).to_bits(), std::f64::consts::SQRT_2.to_bits());
    assert_eq!(debt_math_consts::ln10(&ctx).to_bits(), std::f64::consts::LN_10.to_bits());
    assert_eq!(debt_math_consts::log2e(&ctx).to_bits(), std::f64::consts::LOG2_E.to_bits());
    assert_eq!(debt_math_consts::log10e(&ctx).to_bits(), std::f64::consts::LOG10_E.to_bits());
    assert_eq!(
        debt_math_consts::sqrt1_2(&ctx).to_bits(),
        std::f64::consts::FRAC_1_SQRT_2.to_bits()
    );
",
        ),
    );
    assert!(stdout.contains("ok"), "got stdout:\n{stdout}");
}

#[test]
fn math_exact_members_return_the_node_values() {
    const SOURCE: &str = "export function ceilOf(): number { return Math.ceil(1.2); } \
         export function sqrtOf(): number { return Math.sqrt(4); } \
         export function cbrtOf(): number { return Math.cbrt(27); } \
         export function exp0(): number { return Math.exp(0); } \
         export function expm1_0(): number { return Math.expm1(0); } \
         export function log1(): number { return Math.log(1); } \
         export function log1p0(): number { return Math.log1p(0); } \
         export function log2_8(): number { return Math.log2(8); } \
         export function log10_100(): number { return Math.log10(100); } \
         export function sin0(): number { return Math.sin(0); } \
         export function cos0(): number { return Math.cos(0); } \
         export function tan0(): number { return Math.tan(0); } \
         export function asin0(): number { return Math.asin(0); } \
         export function acos1(): number { return Math.acos(1); } \
         export function atan0(): number { return Math.atan(0); } \
         export function atan2_01(): number { return Math.atan2(0, 1); } \
         export function sinh0(): number { return Math.sinh(0); } \
         export function cosh0(): number { return Math.cosh(0); } \
         export function tanh0(): number { return Math.tanh(0); } \
         export function asinh0(): number { return Math.asinh(0); } \
         export function acosh1(): number { return Math.acosh(1); } \
         export function atanh0(): number { return Math.atanh(0); }";
    let rust = rust_of(SOURCE);
    let stdout = run_generated_crate(
        "debt_math_exact",
        &rust,
        &runtime_main(
            r"
    assert_eq!(debt_math_exact::ceilOf(&ctx), 2.0);
    assert_eq!(debt_math_exact::sqrtOf(&ctx), 2.0);
    assert_eq!(debt_math_exact::cbrtOf(&ctx), 3.0);
    assert_eq!(debt_math_exact::exp0(&ctx), 1.0);
    assert_eq!(debt_math_exact::expm1_0(&ctx), 0.0);
    assert_eq!(debt_math_exact::log1(&ctx), 0.0);
    assert_eq!(debt_math_exact::log1p0(&ctx), 0.0);
    assert_eq!(debt_math_exact::log2_8(&ctx), 3.0);
    assert_eq!(debt_math_exact::log10_100(&ctx), 2.0);
    assert_eq!(debt_math_exact::sin0(&ctx), 0.0);
    assert_eq!(debt_math_exact::cos0(&ctx), 1.0);
    assert_eq!(debt_math_exact::tan0(&ctx), 0.0);
    assert_eq!(debt_math_exact::asin0(&ctx), 0.0);
    assert_eq!(debt_math_exact::acos1(&ctx), 0.0);
    assert_eq!(debt_math_exact::atan0(&ctx), 0.0);
    assert_eq!(debt_math_exact::atan2_01(&ctx), 0.0);
    assert_eq!(debt_math_exact::sinh0(&ctx), 0.0);
    assert_eq!(debt_math_exact::cosh0(&ctx), 1.0);
    assert_eq!(debt_math_exact::tanh0(&ctx), 0.0);
    assert_eq!(debt_math_exact::asinh0(&ctx), 0.0);
    assert_eq!(debt_math_exact::acosh1(&ctx), 0.0);
    assert_eq!(debt_math_exact::atanh0(&ctx), 0.0);
",
        ),
    );
    assert!(stdout.contains("ok"), "got stdout:\n{stdout}");
}

#[test]
fn math_transcendental_members_match_the_node_values() {
    const SOURCE: &str = "export function exp1(): number { return Math.exp(1); } \
         export function log2(): number { return Math.log(2); } \
         export function sin1(): number { return Math.sin(1); } \
         export function cos1(): number { return Math.cos(1); } \
         export function tan1(): number { return Math.tan(1); } \
         export function asin05(): number { return Math.asin(0.5); } \
         export function acos05(): number { return Math.acos(0.5); } \
         export function atan1(): number { return Math.atan(1); } \
         export function atan2_11(): number { return Math.atan2(1, 1); } \
         export function log1p1(): number { return Math.log1p(1); } \
         export function expm1_1(): number { return Math.expm1(1); } \
         export function log2_3(): number { return Math.log2(3); } \
         export function log10_3(): number { return Math.log10(3); } \
         export function sinh1(): number { return Math.sinh(1); } \
         export function cosh1(): number { return Math.cosh(1); } \
         export function tanh1(): number { return Math.tanh(1); } \
         export function asinh1(): number { return Math.asinh(1); } \
         export function acosh2(): number { return Math.acosh(2); } \
         export function atanh05(): number { return Math.atanh(0.5); } \
         export function cbrt2(): number { return Math.cbrt(2); }";
    let rust = rust_of(SOURCE);
    let stdout = run_generated_crate(
        "debt_math_transcendental",
        &rust,
        &runtime_main(
            r"
    close(debt_math_transcendental::exp1(&ctx), 2.718281828459045);
    close(debt_math_transcendental::log2(&ctx), 0.6931471805599453);
    close(debt_math_transcendental::sin1(&ctx), 0.8414709848078965);
    close(debt_math_transcendental::cos1(&ctx), 0.5403023058681398);
    close(debt_math_transcendental::tan1(&ctx), 1.5574077246549023);
    close(debt_math_transcendental::asin05(&ctx), 0.5235987755982989);
    close(debt_math_transcendental::acos05(&ctx), 1.0471975511965979);
    close(debt_math_transcendental::atan1(&ctx), 0.7853981633974483);
    close(debt_math_transcendental::atan2_11(&ctx), 0.7853981633974483);
    close(debt_math_transcendental::log1p1(&ctx), 0.6931471805599453);
    close(debt_math_transcendental::expm1_1(&ctx), 1.718281828459045);
    close(debt_math_transcendental::log2_3(&ctx), 1.584962500721156);
    close(debt_math_transcendental::log10_3(&ctx), 0.47712125471966244);
    close(debt_math_transcendental::sinh1(&ctx), 1.1752011936438014);
    close(debt_math_transcendental::cosh1(&ctx), 1.5430806348152437);
    close(debt_math_transcendental::tanh1(&ctx), 0.7615941559557649);
    close(debt_math_transcendental::asinh1(&ctx), 0.881373587019543);
    close(debt_math_transcendental::acosh2(&ctx), 1.3169578969248166);
    close(debt_math_transcendental::atanh05(&ctx), 0.5493061443340548);
    close(debt_math_transcendental::cbrt2(&ctx), 1.2599210498948732);
",
        ),
    );
    assert!(stdout.contains("ok"), "got stdout:\n{stdout}");
}

#[test]
fn unsupported_math_member_is_refused_without_emitting_rust() {
    for source in [
        "export function f(): number { return Math.sumPrecise([1, 2, 3]); }",
        "export function f(): number { return Math.f16round(1); }",
    ] {
        let out = compile(source);
        assert!(
            out.has_errors(),
            "an unsupported Math member must be a hard error; got {:?}",
            out.diagnostics
        );
        let message = out
            .diagnostics
            .errors()
            .find(|d| d.code.as_str() == "E0406")
            .map_or_else(
                || panic!("expected an E0406 refusal; got {:?}", out.diagnostics),
                |d| d.message.clone(),
            );
        assert!(
            message.contains("is not supported"),
            "the refusal must name the unsupported member; got: {message}"
        );
        assert!(
            out.rust_source.is_none(),
            "no Rust may be emitted for a refused Math member; got:\n{:?}",
            out.rust_source
        );
    }
}

#[test]
fn non_numeric_math_argument_is_refused_without_emitting_rust() {
    for source in [
        "export function f(): number { return Math.floor(\"1.5\"); }",
        "export function f(): number { return Math.max(true, 1); }",
    ] {
        let out = compile(source);
        assert!(
            out.has_errors(),
            "a non-numeric Math argument must be a hard error; got {:?}",
            out.diagnostics
        );
        assert!(
            out.diagnostics
                .errors()
                .any(|d| d.code.as_str() == "E0406" && d.message.contains("must be a number")),
            "the refusal must explain that the argument must be a number; got {:?}",
            out.diagnostics
        );
        assert!(
            out.rust_source.is_none(),
            "no Rust may be emitted for a refused Math argument; got:\n{:?}",
            out.rust_source
        );
    }
}

#[test]
fn math_method_used_as_a_value_is_refused_without_emitting_rust() {
    const SOURCE: &str = "export function f(): number { const g = Math.floor; return 1; }";
    let out = compile(SOURCE);
    assert!(
        out.has_errors(),
        "using a Math method as a value must be a hard error; got {:?}",
        out.diagnostics
    );
    assert!(
        out.diagnostics
            .errors()
            .any(|d| d.code.as_str() == "E0406" && d.message.contains("Math.floor")),
        "the refusal must name Math.floor; got {:?}",
        out.diagnostics
    );
    assert!(
        out.rust_source.is_none(),
        "no Rust may be emitted when a Math method is used as a value; got:\n{:?}",
        out.rust_source
    );
}

#[test]
fn user_class_named_math_is_not_hijacked_by_the_builtin_dispatch() {
    const SOURCE: &str = "class Math { static floor(x: number): number { return 42; } } \
         export function got(): number { return Math.floor(1.5); }";
    let rust = rust_of(SOURCE);
    let stdout = run_generated_crate(
        "debt_math_user_class",
        &rust,
        &runtime_main(
            r"
    assert_eq!(debt_math_user_class::got(&ctx), 42.0);
",
        ),
    );
    assert!(stdout.contains("ok"), "got stdout:\n{stdout}");
}
