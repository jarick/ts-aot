use ts_aot_driver::{CompileOptions, Driver, EmitStage};
use ts_aot_test_support::{check_generated_crate, run_generated_crate};

fn compile_module(source: &str) -> ts_aot_driver::DriverOutput {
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
    let out = compile_module(source);
    assert!(
        !out.has_errors(),
        "must compile through the full pipeline; got {:?}",
        out.diagnostics
    );
    out.rust_source
        .expect("emit-rust must populate rust_source")
}

fn norm(rust: &str) -> String {
    rust.chars().filter(|c| !c.is_whitespace()).collect()
}

fn messages(source: &str) -> String {
    let out = compile_module(source);
    assert!(
        out.has_errors(),
        "the comparison must be rejected, not silently lowered; got {:?}",
        out.diagnostics
    );
    out.diagnostics
        .iter()
        .map(|d| format!("{}: {}", d.code.as_str(), d.message))
        .collect::<Vec<_>>()
        .join("\n")
}

fn assert_composite_negation_widening(flat: &str, rust: &str) {
    assert!(
        flat.contains("->f64{return-((((a)asf64)+((b)asf64)));}"),
        "a negation of a composite expression must widen both operands to `f64` before the \
         negation; got:\n{rust}"
    );
    assert!(
        flat.contains("->f64{return-((((a)asf64)*((b)asf64)));}"),
        "a negated product must widen both operands to `f64` before the multiplication; got:\n{rust}"
    );
    assert!(
        flat.contains("->f64{return-((((a)asf64)+((b)asf64)))+0.5;}"),
        "the negated sum inside a wider `f64` expression must stay in `f64`; got:\n{rust}"
    );
    assert!(
        flat.contains("->f64{return(1.5+-(((a)asf64)))+-(((a)asf64));}"),
        "each `-a` feeding a `number` sum must negate the `f64` value; got:\n{rust}"
    );
    assert!(
        flat.contains("->f64{return(((a)asf64)+((b)asf64));}"),
        "an `i64` binary expression returned as `number` must widen both operands to `f64`; \
         got:\n{rust}"
    );
    assert!(
        flat.contains("->f64{return-(((y)asf64));}"),
        "`-y` on an `i64` local must widen to `f64` before the negation; got:\n{rust}"
    );
    assert!(
        flat.contains("->f64{return-(((o.v.borrow().clone())asf64));}"),
        "`-o.v` on an `i64` field must widen to `f64` before the negation; got:\n{rust}"
    );
    assert!(
        flat.contains("->f64{return-(((id(__ctx,a))asf64));}"),
        "`-id(a)` on an `i64` call must widen to `f64` before the negation; got:\n{rust}"
    );
    assert!(
        !flat.contains("(a+b)"),
        "no sum may stay in the `i64` domain when the destination is `number`; got:\n{rust}"
    );
}

#[test]
fn strict_equality_of_two_optionals_with_the_same_inner_type_keeps_the_option_comparison() {
    const SOURCE: &str = "export function cmp(a: number | null, b: number | null): boolean { return a === b; } \
         export function cmpStr(a: string | null, b: string | null): boolean { return a === b; }";
    const MAIN: &str = r#"
use ts_aot_runtime::{Bump, Ctx, Host};

struct NoHost;
impl Host for NoHost {}

fn main() {
    let host = NoHost;
    let bump = Bump::new();
    let ctx = Ctx { arena: &bump, host: &host };
    // JavaScript: 1 === 1 is true, 1 === 2 is false, null === null is true,
    // 1 === null is false.
    assert!(backend_compare_neg_string::cmp(&ctx, Some(1.0), Some(1.0)));
    assert!(!backend_compare_neg_string::cmp(&ctx, Some(1.0), Some(2.0)));
    assert!(backend_compare_neg_string::cmp(&ctx, None, None));
    assert!(!backend_compare_neg_string::cmp(&ctx, Some(1.0), None));
    assert!(!backend_compare_neg_string::cmp(&ctx, None, Some(1.0)));
    // The same for a string inner type.
    let s = Some(ts_aot_runtime::JsString::from("x"));
    assert!(backend_compare_neg_string::cmpStr(&ctx, s.clone(), s.clone()));
    assert!(!backend_compare_neg_string::cmpStr(&ctx, s.clone(), None));
    assert!(backend_compare_neg_string::cmpStr(&ctx, None, None));
    println!("ok");
}
"#;
    let rust = rust_of(SOURCE);
    let flat = norm(&rust);
    assert!(
        flat.contains("a==b"),
        "two optionals with the same inner type keep the plain `Option` comparison; got:\n{rust}"
    );
    assert!(
        flat.contains("Option<f64>") && flat.contains("Option<ts_aot_runtime::JsString"),
        "the same-inner optionals stay `Option<T>`; got:\n{rust}"
    );
    check_generated_crate("backend_compare_neg_string", &rust);

    let stdout = run_generated_crate("backend_compare_neg_string", &rust, MAIN);
    assert!(stdout.contains("ok"), "got stdout:\n{stdout}");
}

#[test]
fn optional_string_call_arguments_are_owned_at_generated_call_sites() {
    const SOURCE: &str = "export function eq(a: string | null, b: string | null): boolean { return a === b; } \
         export function twice(a: string | null): boolean { return eq(a, a); } \
         export function both(a: string | null): boolean { let s = a; return eq(s, s); } \
         export function one(a: string | null): boolean { return eq(a, null); }";
    const MAIN: &str = r#"
use ts_aot_runtime::{Bump, Ctx, Host, JsString};

struct NoHost;
impl Host for NoHost {}

fn main() {
    let host = NoHost;
    let bump = Bump::new();
    let ctx = Ctx { arena: &bump, host: &host };
    let s = Some(JsString::from("x"));
    assert!(backend_compare_neg_string::twice(&ctx, s.clone()));
    assert!(backend_compare_neg_string::twice(&ctx, None));
    assert!(backend_compare_neg_string::both(&ctx, s.clone()));
    assert!(backend_compare_neg_string::both(&ctx, None));
    assert!(!backend_compare_neg_string::one(&ctx, s.clone()));
    assert!(backend_compare_neg_string::one(&ctx, None));
    assert!(backend_compare_neg_string::eq(&ctx, s.clone(), s.clone()));
    assert!(!backend_compare_neg_string::eq(
        &ctx,
        s.clone(),
        Some(JsString::from("y"))
    ));
    assert!(!backend_compare_neg_string::eq(&ctx, None, s));
    assert!(backend_compare_neg_string::eq(&ctx, None, None));
    println!("ok");
}
"#;
    let rust = rust_of(SOURCE);
    let flat = norm(&rust);
    assert!(
        flat.contains("returneq(__ctx,a.clone(),a.clone())"),
        "a forwarded optional string parameter must be cloned for each use; got:\n{rust}"
    );
    assert!(
        flat.contains("returneq(__ctx,s.clone(),s.clone())"),
        "a copied optional string local must be cloned for each use; got:\n{rust}"
    );
    check_generated_crate("backend_compare_neg_string", &rust);

    let stdout = run_generated_crate("backend_compare_neg_string", &rust, MAIN);
    assert!(stdout.contains("ok"), "got stdout:\n{stdout}");
}

#[test]
fn strict_equality_of_two_optionals_with_different_inner_types_is_reported() {
    let report =
        messages("export function f(a: number | null, b: i64 | null): boolean { return a === b; }");
    assert!(
        report.contains("P0022"),
        "two optionals with different inner types must be reported as P0022; got:\n{report}"
    );
    assert!(
        report.contains("==="),
        "the message must name the operator; got:\n{report}"
    );

    let report =
        messages("export function f(a: i32 | null, b: f64 | null): boolean { return a !== b; }");
    assert!(
        report.contains("P0022") && report.contains("!=="),
        "`!==` over different inner types must be reported too; got:\n{report}"
    );

    let report =
        messages("export function f(a: i64 | null, b: i32 | null): boolean { return a === b; }");
    assert!(
        report.contains("P0022"),
        "two integer inner types of different width must be reported too; got:\n{report}"
    );
}

#[test]
fn strict_equality_of_two_optional_structs_is_reported() {
    let report = messages(
        "class C { n: number; constructor() { this.n = 1; } } \
         export function f(a: C | null, b: C | null): boolean { return a === b; }",
    );
    assert!(
        report.contains("P0022"),
        "two optional structures must be reported as P0022; got:\n{report}"
    );
    assert!(
        report.contains("PartialEq"),
        "the message must explain the missing `PartialEq`; got:\n{report}"
    );
}

#[test]
fn composite_negation_widens_integer_operands_to_f64() {
    const SOURCE: &str = "export function neg(a: i64, b: i64): number { return -(a + b); } \
         export function negMul(a: i64, b: i64): number { return -(a * b); } \
         export function negSumHalf(a: i64, b: i64): number { return -(a + b) + 0.5; } \
         export function neg2(a: i64): number { return 1.5 + -a + -a; } \
         export function add(a: i64, b: i64): number { return a + b; } \
         export function negLocal(y: i64): number { return -y; } \
         export function negField(o: Box): number { return -o.v; } \
         export function negCall(a: i64): number { return -id(a); } \
         export function bitnot(a: i64, b: i64): number { return ~(a + b); } \
         class Box { v: i64; constructor(v: i64) { this.v = v; } } \
         function id(x: i64): i64 { return x; }";
    const MAIN: &str = r#"
use ts_aot_runtime::{Bump, Ctx, Host};

struct NoHost;
impl Host for NoHost {}

fn main() {
    let host = NoHost;
    let bump = Bump::new();
    let ctx = Ctx { arena: &bump, host: &host };
    // JavaScript: -(2 + 3) = -5, -(2 * 3) = -6, -(2 + 3) + 0.5 = -4.5,
    // 1.5 + (-2) + (-2) = -2.5, 2 + 3 = 5, -(5) = -5, -(7) = -7, -(4) = -4.
    assert_eq!(backend_compare_neg_string::neg(&ctx, 2, 3), -5.0);
    assert_eq!(backend_compare_neg_string::negMul(&ctx, 2, 3), -6.0);
    assert_eq!(backend_compare_neg_string::negSumHalf(&ctx, 2, 3), -4.5);
    assert_eq!(backend_compare_neg_string::neg2(&ctx, 2), -2.5);
    assert_eq!(backend_compare_neg_string::add(&ctx, 2, 3), 5.0);
    assert_eq!(backend_compare_neg_string::negLocal(&ctx, 5), -5.0);
    assert_eq!(
        backend_compare_neg_string::neg(&ctx, 4611686018427387904, 4611686018427387904),
        -9223372036854775808.0
    );
    assert_eq!(backend_compare_neg_string::neg(&ctx, -5, 3), 2.0);
    assert_eq!(
        backend_compare_neg_string::neg(&ctx, i64::MIN, 0),
        9223372036854775808.0
    );
    assert_eq!(
        backend_compare_neg_string::negMul(&ctx, 4611686018427387904, 4611686018427387904),
        -2.1267647932558654e37
    );
    assert_eq!(
        backend_compare_neg_string::negMul(&ctx, 2147483648, 4294967296),
        -9223372036854775808.0
    );
    assert_eq!(
        backend_compare_neg_string::negSumHalf(&ctx, 4611686018427387904, 4611686018427387904),
        -9223372036854775808.0
    );
    assert_eq!(
        backend_compare_neg_string::neg2(&ctx, i64::MIN),
        18446744073709551616.0
    );
    assert_eq!(
        backend_compare_neg_string::negLocal(&ctx, i64::MIN),
        9223372036854775808.0
    );
    assert_eq!(
        backend_compare_neg_string::add(&ctx, 4611686018427387904, 4611686018427387904),
        9223372036854775808.0
    );
    assert_eq!(
        backend_compare_neg_string::negField(
            &ctx,
            backend_compare_neg_string::Box {
                v: ::std::rc::Rc::new(::core::cell::RefCell::new(7)),
                __ts_aot_identity: ::std::rc::Rc::new(()),
            },
        ),
        -7.0
    );
    assert_eq!(backend_compare_neg_string::negCall(&ctx, 4), -4.0);
    // JavaScript: ~(1 + 2) = ~3 = -4.
    assert_eq!(backend_compare_neg_string::bitnot(&ctx, 1, 2), -4.0);
    println!("ok");
}
"#;
    let rust = rust_of(SOURCE);
    let flat = norm(&rust);
    assert_composite_negation_widening(&flat, &rust);
    check_generated_crate("backend_compare_neg_string", &rust);

    let stdout = run_generated_crate("backend_compare_neg_string", &rust, MAIN);
    assert!(stdout.contains("ok"), "got stdout:\n{stdout}");
}

#[test]
fn optional_string_index_uses_the_string_index_helper() {
    const SOURCE: &str = "export function idx(s: string | null, i: number): string | null | undefined { \
         return s?.[i]; }";
    const MAIN: &str = r#"
use ts_aot_runtime::{Bump, Ctx, Host};

struct NoHost;
impl Host for NoHost {}

fn main() {
    let host = NoHost;
    let bump = Bump::new();
    let ctx = Ctx { arena: &bump, host: &host };
    // JavaScript: "hello"[1] is "e", and a nullish receiver short-circuits to
    // undefined (one `Option::None` here).
    let hello = Some(ts_aot_runtime::JsString::from("hello"));
    assert_eq!(
        backend_compare_neg_string::idx(&ctx, hello, 1.0).map(|c| c.to_std_string_lossy()),
        Some("e".to_owned())
    );
    assert_eq!(backend_compare_neg_string::idx(&ctx, None, 1.0), None);
    println!("ok");
}
"#;
    let rust = rust_of(SOURCE);
    let flat = norm(&rust);
    assert!(
        flat.contains("__ts_aot_string_char_at"),
        "`s?.[i]` on a string must go through the string-index helper; got:\n{rust}"
    );
    assert!(
        !flat.contains("o[iasusize]"),
        "the `JsString` must not be indexed directly (E0608); got:\n{rust}"
    );
    check_generated_crate("backend_compare_neg_string", &rust);

    let stdout = run_generated_crate("backend_compare_neg_string", &rust, MAIN);
    assert!(stdout.contains("ok"), "got stdout:\n{stdout}");
}
