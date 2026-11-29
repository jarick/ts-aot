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

fn assert_refused(source: &str, code: &str, needle: &str) {
    let out = compile(source);
    assert!(
        out.has_errors(),
        "the program must be refused; got {:?}",
        out.diagnostics
    );
    assert!(
        out.diagnostics
            .errors()
            .any(|d| d.code.as_str() == code && d.message.contains(needle)),
        "expected a `{code}` diagnostic mentioning `{needle}`; got {:?}",
        out.diagnostics
    );
    assert!(
        out.rust_source.is_none(),
        "no Rust may be emitted for a refused program; got:\n{:?}",
        out.rust_source
    );
}

fn runtime_main(body: &str) -> String {
    let prelude = r"
use ts_aot_runtime::{Bump, Ctx, Host};

struct NoHost;
impl Host for NoHost {}

fn main() {
    let host = NoHost;
    let bump = Bump::new();
    let ctx = Ctx { arena: &bump, host: &host };
";
    format!("{prelude}{body}    println!(\"ok\");\n}}\n")
}

#[test]
fn hypot_lets_an_infinite_argument_win_over_a_nan_argument() {
    const SOURCE: &str = "export function nanThenInf(): number { return Math.hypot(0/0, 1/0); } \
         export function infThenNan(): number { return Math.hypot(1/0, 0/0); } \
         export function negInfThenNan(): number { return Math.hypot(-1/0, 0/0); } \
         export function nanOnly(): number { return Math.hypot(0/0, 3); } \
         export function plain(): number { return Math.hypot(3, 4); } \
         export function none(): number { return Math.hypot(); } \
         export function three(): number { return Math.hypot(3, 4, 12); } \
         export function zeros(): number { return Math.hypot(-0, -0); }";
    let rust = rust_of(SOURCE);
    let stdout = run_generated_crate(
        "fx_hypot_mod_hypot",
        &rust,
        &runtime_main(
            r"
    assert_eq!(fx_hypot_mod_hypot::nanThenInf(&ctx), f64::INFINITY);
    assert_eq!(fx_hypot_mod_hypot::infThenNan(&ctx), f64::INFINITY);
    assert_eq!(fx_hypot_mod_hypot::negInfThenNan(&ctx), f64::INFINITY);
    assert!(fx_hypot_mod_hypot::nanOnly(&ctx).is_nan());
    assert_eq!(fx_hypot_mod_hypot::plain(&ctx), 5.0);
    assert_eq!(fx_hypot_mod_hypot::none(&ctx), 0.0);
    assert_eq!(fx_hypot_mod_hypot::three(&ctx), 13.0);
    assert_eq!(fx_hypot_mod_hypot::zeros(&ctx).to_bits(), 0.0f64.to_bits());
",
        ),
    );
    assert!(stdout.contains("ok"), "got stdout:\n{stdout}");
}

#[test]
fn modulo_follows_javascript_for_literal_runtime_and_narrow_integer_divisors() {
    const SOURCE: &str = "export function literalZero(): number { return 7 % 0; } \
         export function by(x: i64, y: i64): number { return x % y; } \
         export function plusOne(x: i64, y: i64): number { return (x % y) + 1; } \
         export function sevenByTwo(): number { return 7 % 2; } \
         export function negSevenByTwo(): number { return -7 % 2; } \
         export function sevenByNegTwo(): number { return 7 % -2; } \
         export function zeroByFive(): number { return 0 % 5; } \
         export function halves(): number { return 5.5 % 2; } \
         export function negZero(): number { return -0 % 3; } \
         export function huge(): number { return 1e300 % 7; } \
         export function i32By(x: i32, y: i32): number { return x % y; } \
         export function u8By(x: u8, y: u8): number { return x % y; }";
    let rust = rust_of(SOURCE);
    let stdout = run_generated_crate(
        "fx_hypot_mod_modulo",
        &rust,
        &runtime_main(
            r"
    assert!(fx_hypot_mod_modulo::literalZero(&ctx).is_nan());
    assert!(fx_hypot_mod_modulo::by(&ctx, 7i64, 0i64).is_nan());
    assert!(fx_hypot_mod_modulo::plusOne(&ctx, 7i64, 0i64).is_nan());
    assert_eq!(fx_hypot_mod_modulo::by(&ctx, 7i64, 2i64), 1.0);
    assert_eq!(fx_hypot_mod_modulo::sevenByTwo(&ctx), 1.0);
    assert_eq!(fx_hypot_mod_modulo::negSevenByTwo(&ctx), -1.0);
    assert_eq!(fx_hypot_mod_modulo::sevenByNegTwo(&ctx), 1.0);
    assert_eq!(fx_hypot_mod_modulo::zeroByFive(&ctx).to_bits(), 0.0f64.to_bits());
    assert_eq!(fx_hypot_mod_modulo::halves(&ctx), 1.5);
    assert_eq!(fx_hypot_mod_modulo::negZero(&ctx).to_bits(), (-0.0f64).to_bits());
    assert_eq!(fx_hypot_mod_modulo::huge(&ctx), 1.0);
    assert!(fx_hypot_mod_modulo::i32By(&ctx, 7i32, 0i32).is_nan());
    assert_eq!(fx_hypot_mod_modulo::i32By(&ctx, 7i32, 2i32), 1.0);
    assert!(fx_hypot_mod_modulo::u8By(&ctx, 7u8, 0u8).is_nan());
    assert_eq!(fx_hypot_mod_modulo::u8By(&ctx, 7u8, 2u8), 1.0);
",
        ),
    );
    assert!(stdout.contains("ok"), "got stdout:\n{stdout}");
}

#[test]
fn negating_an_integer_math_argument_keeps_the_javascript_negative_zero() {
    const SOURCE: &str = "export function signFromLocal(): number { let x = 0; return Math.sign(-x); } \
         export function signFromInt(x: i64): number { return Math.sign(-x); } \
         export function floorFromInt(x: i64): number { return Math.floor(-x); } \
         export function truncFromInt(x: i64): number { return Math.trunc(-x); } \
         export function roundFromInt(x: i64): number { return Math.round(-x); } \
         export function absFromInt(x: i64): number { return Math.abs(-x); } \
         export function signFromFloat(x: number): number { return Math.sign(-x); }";
    let rust = rust_of(SOURCE);
    let stdout = run_generated_crate(
        "fx_hypot_mod_negzero",
        &rust,
        &runtime_main(
            r"
    assert_eq!(fx_hypot_mod_negzero::signFromLocal(&ctx).to_bits(), (-0.0f64).to_bits());
    assert_eq!(fx_hypot_mod_negzero::signFromInt(&ctx, 0i64).to_bits(), (-0.0f64).to_bits());
    assert_eq!(fx_hypot_mod_negzero::floorFromInt(&ctx, 0i64).to_bits(), (-0.0f64).to_bits());
    assert_eq!(fx_hypot_mod_negzero::truncFromInt(&ctx, 0i64).to_bits(), (-0.0f64).to_bits());
    assert_eq!(fx_hypot_mod_negzero::roundFromInt(&ctx, 0i64).to_bits(), (-0.0f64).to_bits());
    assert_eq!(fx_hypot_mod_negzero::absFromInt(&ctx, 0i64).to_bits(), 0.0f64.to_bits());
    assert_eq!(fx_hypot_mod_negzero::signFromInt(&ctx, 2i64), -1.0);
    assert_eq!(fx_hypot_mod_negzero::floorFromInt(&ctx, 2i64), -2.0);
    assert_eq!(fx_hypot_mod_negzero::signFromFloat(&ctx, 0.0).to_bits(), (-0.0f64).to_bits());
",
        ),
    );
    assert!(stdout.contains("ok"), "got stdout:\n{stdout}");
}

const SUPER_RECEIVER: &str = "class A { v: number = 0; self(): A { this.v = 5; return this; } } \
     class B extends A { m(): A { return super.self(); } } \
     export function got(): number { const b = new B(); const a: A = b.m(); return a.v; }";

const INHERITED_RECEIVER: &str = "class A { v: number = 0; self(): A { this.v = 5; return this; } } \
     class B extends A {} \
     export function got(): number { const b = new B(); const a: A = b.self(); return a.v; }";

#[test]
fn a_receiver_returning_super_method_in_a_parent_typed_slot_is_refused() {
    assert_refused(SUPER_RECEIVER, "E0514", "returns its receiver");
}

#[test]
fn an_inherited_receiver_returning_method_in_a_parent_typed_slot_is_refused() {
    assert_refused(INHERITED_RECEIVER, "E0514", "returns its receiver");
}

#[test]
fn every_other_parent_typed_position_of_a_receiver_returning_method_is_refused() {
    assert_refused(
        "class A { v: number = 0; self(): A { this.v = 5; return this; } } \
         class B extends A { m(): A { return super.self(); } } \
         export function got(): number { const b = new B(); const a = b.m(); return a.v; }",
        "E0514",
        "returns its receiver",
    );
    assert_refused(
        "class A { v: number = 0; self(): A { this.v = 5; return this; } } \
         class B extends A { m(): A { return super.self(); } } \
         function takeA(x: A): number { return x.v; } \
         export function got(): number { const b = new B(); return takeA(b.m()); }",
        "E0514",
        "returns its receiver",
    );
    assert_refused(
        "class A { v: number = 0; self(): A { this.v = 5; return this; } } \
         class B extends A { m(): A { return super.self(); } } \
         export function got(): number { const b = new B(); const xs: A[] = [b.m()]; return xs[0].v; }",
        "E0514",
        "returns its receiver",
    );
    assert_refused(
        "class A { v: number = 0; self(): A { this.v = 5; return this; } } \
         class B extends A { m(): A { return super.self(); } } \
         class C extends B { n(): A { return super.m(); } } \
         export function got(): number { const c = new C(); const a: A = c.n(); return a.v; }",
        "E0514",
        "returns its receiver",
    );
    assert_refused(
        "class A { v: number = 0; self(flag: boolean): A { this.v = 5; return this; } } \
         class B extends A { m(flag: boolean): A { if (flag) { return super.self(flag); } \
         return super.self(flag); } } \
         export function got(): number { const b = new B(); const a: A = b.m(true); return a.v; }",
        "E0514",
        "returns its receiver",
    );
}

#[test]
fn a_receiver_returning_method_still_returns_the_subclass_value_when_bound_as_the_subclass() {
    const SOURCE: &str = "class A { v: number = 0; self(): A { this.v = 5; return this; } } \
         class B extends A { m(): A { return super.self(); } } \
         export function got(): number { const b = new B(); const a: B = b.m(); return a.v; }";
    let rust = rust_of(SOURCE);
    let stdout = run_generated_crate(
        "fx_hypot_mod_receiver",
        &rust,
        &runtime_main(
            r"
    assert_eq!(fx_hypot_mod_receiver::got(&ctx), 5.0);
",
        ),
    );
    assert!(stdout.contains("ok"), "got stdout:\n{stdout}");
}

#[test]
fn a_discarded_receiver_returning_call_still_compiles() {
    const SOURCE: &str = "class A { v: number = 0; self(): A { this.v = 5; return this; } } \
         class B extends A { m(): A { return super.self(); } } \
         export function got(): number { new B().m(); return 3; }";
    let rust = rust_of(SOURCE);
    let stdout = run_generated_crate(
        "fx_hypot_mod_discard",
        &rust,
        &runtime_main(
            r"
    assert_eq!(fx_hypot_mod_discard::got(&ctx), 3.0);
",
        ),
    );
    assert!(stdout.contains("ok"), "got stdout:\n{stdout}");
}

#[test]
fn an_integer_only_division_is_refused_without_emitting_rust() {
    const SOURCE: &str = "export function plainDiv(d: i64): i64 { return 12 / d; }";
    assert_refused(SOURCE, "E0300", "always produces a JavaScript number");
}
