use std::sync::atomic::{AtomicU64, Ordering};

use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};
use ts_aot_test_support::{check_generated_crate, run_generated_crate};

static NODE_COUNTER: AtomicU64 = AtomicU64::new(0);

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

fn rust_of(label: &str, source: &str) -> String {
    let out = compile(source);
    assert!(
        !out.has_errors(),
        "{label}: must compile through the full pipeline; got {:?}",
        out.diagnostics
    );
    out.rust_source
        .expect("emit-rust must populate rust_source")
}

fn compact(rust: &str) -> String {
    rust.chars().filter(|c| !c.is_whitespace()).collect()
}

fn error_message(out: &DriverOutput, code: &str) -> String {
    out.diagnostics
        .errors()
        .find(|diagnostic| diagnostic.code.as_str() == code)
        .unwrap_or_else(|| panic!("expected a {code} error; got {:?}", out.diagnostics))
        .message
        .clone()
}

fn node_stdout(label: &str, source: &str) -> std::process::Output {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_fx_rv10_{}_{}_{}",
        std::process::id(),
        label,
        counter
    ));
    std::fs::create_dir(&dir).expect("create the node fixture directory exclusively");
    let file = dir.join("fixture.ts");
    std::fs::write(&file, format!("{source}\nconsole.log(String(got()));\n"))
        .expect("write the node fixture");
    let output = std::process::Command::new("node")
        .arg("--experimental-strip-types")
        .arg(&file)
        .output()
        .expect("run node --experimental-strip-types");
    let _ = std::fs::remove_dir_all(&dir);
    output
}

fn node_number(label: &str, source: &str) -> f64 {
    let output = node_stdout(label, source);
    assert!(
        output.status.success(),
        "{label}: node --experimental-strip-types must run the fixture;\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let printed = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    printed.parse::<f64>().unwrap_or_else(|_| {
        panic!("{label}: node must print a number for `got()`; got {printed:?}")
    })
}

fn generated_main(package: &str, expected: f64) -> String {
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\n\
         struct NoHost;\nimpl Host for NoHost {{}}\n\n\
         fn main() {{\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    \
         assert_eq!({package}::got(&ctx), {expected:?});\n}}\n"
    )
}

fn run_got(label: &str, package: &str, source: &str, expected: f64) {
    assert_eq!(
        node_number(label, source),
        expected,
        "{label}: node --experimental-strip-types must print {expected}"
    );
    let rust = rust_of(label, source);
    let main = generated_main(package, expected);
    let _ = run_generated_crate(package, &rust, &main);
}

#[test]
fn an_all_returning_switch_case_with_if_else_returns_is_not_refused() {
    const LABEL: &str = "rv10_switch_if_else_case";
    const SOURCE: &str = "function f(x: number): number | null { \
             switch (x) { default: return 3; \
                 case 1: if (x > 0) { return 1; } else { return 2; } } } \
         export function got(): number { return (f(1) ?? 100) + (f(5) ?? 100); }";
    assert_eq!(
        node_number(LABEL, SOURCE),
        4.0,
        "{LABEL}: node must return 4 because the switch covers every path"
    );
    run_got(LABEL, "rv10_switch_if_else_case", SOURCE, 4.0);
}

#[test]
fn an_all_returning_switch_case_with_a_try_catch_terminator_is_not_refused() {
    const LABEL: &str = "rv10_switch_try_catch_case";
    const SOURCE: &str = "function f(x: number): number | null { \
             switch (x) { default: return 3; \
                 case 1: try { return 1; } catch { return 2; } } } \
         export function got(): number { return (f(1) ?? 100) + (f(5) ?? 100); }";
    assert_eq!(
        node_number(LABEL, SOURCE),
        4.0,
        "{LABEL}: node must return 4 because the switch covers every path"
    );
    let out = compile(SOURCE);
    assert!(
        !out.has_errors(),
        "{LABEL}: a try/catch pair that returns on every path terminates the case, so the \
         unreachable implicit break must not count as completion; got {:?}",
        out.diagnostics
    );
    let rust = out
        .rust_source
        .expect("emit-rust must populate rust_source");
    let _ = run_generated_crate(
        "rv10_switch_try_catch_case",
        &rust,
        &generated_main("rv10_switch_try_catch_case", 4.0),
    );
}

#[test]
fn an_all_returning_nested_switch_case_is_not_refused() {
    const LABEL: &str = "rv10_switch_nested_case";
    const SOURCE: &str = "function f(x: number): number | null { \
             switch (x) { default: return 3; \
                 case 1: switch (x) { case 1: return 1; default: return 2; } } } \
         export function got(): number { return (f(1) ?? 100) + (f(5) ?? 100); }";
    assert_eq!(
        node_number(LABEL, SOURCE),
        4.0,
        "{LABEL}: node must return 4 because both switches cover every path"
    );
    run_got(LABEL, "rv10_switch_nested_case", SOURCE, 4.0);
}

#[test]
fn a_break_nested_in_an_if_that_precedes_the_case_terminator_is_a_completion() {
    const LABEL: &str = "rv10_break_in_if_completion";
    const SOURCE: &str = "function f(x: number, c: boolean): number | undefined { \
             switch (x) { case 1: if (c) { break; } case 2: return 1; default: return 2; } } \
         export function got(): number { return (f(1, true) ?? 10) + (f(2, false) ?? 10); }";
    assert_eq!(
        node_number(LABEL, SOURCE),
        11.0,
        "{LABEL}: node must see the reachable `break` leave the switch and `f` return undefined"
    );
    let rust = rust_of(LABEL, SOURCE);
    let flat = compact(&rust);
    assert!(
        !flat.contains("unreachable"),
        "{LABEL}: the reachable `break` path completes `f`, so no unreachable terminator may be emitted; \
         got:\n{rust}"
    );
    assert!(
        flat.contains("return::core::option::Option::None;"),
        "{LABEL}: the absent fallthrough must resolve `undefined`; got:\n{rust}"
    );
    let _ = run_generated_crate(
        "rv10_break_in_if_completion",
        &rust,
        &generated_main("rv10_break_in_if_completion", 11.0),
    );
}

#[test]
fn a_break_nested_in_a_block_that_precedes_the_case_terminator_is_a_completion() {
    const LABEL: &str = "rv10_break_in_block_completion";
    const SOURCE: &str = "function f(x: number): number | undefined { \
             switch (x) { case 1: { if (x > 0) { break; } } default: return 2; } } \
         export function got(): number { return (f(1) ?? 10) + (f(-1) ?? 10); }";
    assert_eq!(
        node_number(LABEL, SOURCE),
        12.0,
        "{LABEL}: node must see the reachable `break` leave the switch and `f` return undefined"
    );
    run_got(LABEL, "rv10_break_in_block_completion", SOURCE, 12.0);
}

#[test]
fn a_break_nested_in_an_if_else_that_precedes_the_case_terminator_is_a_completion() {
    const LABEL: &str = "rv10_break_in_if_else_completion";
    const SOURCE: &str = "function f(x: number, c: boolean): number | undefined { \
             switch (x) { case 1: if (c) { break; } else { return 1; } default: return 2; } } \
         export function got(): number { return (f(1, true) ?? 10) + (f(7, false) ?? 10); }";
    assert_eq!(
        node_number(LABEL, SOURCE),
        12.0,
        "{LABEL}: node must see the reachable `break` leave the switch and `f` return undefined"
    );
    run_got(LABEL, "rv10_break_in_if_else_completion", SOURCE, 12.0);
}

#[test]
fn a_reachable_break_with_a_null_only_payload_is_refused_after_the_analysis_change() {
    const LABEL: &str = "rv10_break_null_only_payload";
    const SOURCE: &str = "function f(x: number, c: boolean): number | null { \
             switch (x) { case 1: if (c) { break; } case 2: return 1; default: return 2; } } \
         export function got(): number { return (f(1, true) ?? 10) + (f(2, false) ?? 10); }";
    assert_eq!(
        node_number(LABEL, SOURCE),
        11.0,
        "{LABEL}: node must complete `f` with `undefined`"
    );
    let out = compile(SOURCE);
    assert!(
        out.diagnostics.errors().any(|d| d.code.as_str() == "P0025"),
        "{LABEL}: with the reachable break counted, the `number | null` payload cannot represent \
         the absent `undefined`; the program must be refused instead of panicking at runtime; got \
         {:?}",
        out.diagnostics
    );
}

#[test]
fn a_null_assertion_does_not_prove_a_return_is_non_null() {
    const LABEL: &str = "rv10_null_as_number";
    const SOURCE: &str = "function f(c: boolean): number | null { \
             if (c) { return null as number; } } \
         export function got(): number { \
             const a = f(true); \
             return (a === undefined ? 100 : a === null ? 2 : 3) + (f(false) ?? 1000); }";
    assert_eq!(
        node_number(LABEL, SOURCE),
        1002.0,
        "{LABEL}: node must return `null` from `f(true)` and `undefined` from `f(false)`"
    );
    let out = compile(SOURCE);
    let message = error_message(&out, "P0025");
    assert!(
        message.contains("completes without returning a value"),
        "{LABEL}: the refusal must say the function completes without a value; got: {message}"
    );
}

#[test]
fn an_angle_bracket_null_assertion_is_treated_like_the_as_assertion() {
    const LABEL: &str = "rv10_angle_bracket_null";
    const SOURCE: &str = "function f(c: boolean): number | null { \
             if (c) { return <number>null; } } \
         export function got(): number { \
             const a = f(true); \
             return (a === undefined ? 100 : a === null ? 2 : 3) + (f(false) ?? 1000); }";
    let out = compile(SOURCE);
    let message = error_message(&out, "P0025");
    assert!(
        message.contains("completes without returning a value"),
        "{LABEL}: `<number>null` must not prove the return non-null either; got: {message}"
    );
}

#[test]
fn a_null_literal_assertion_is_refused_instead_of_emitting_unit() {
    const LABEL: &str = "rv10_null_literal_assertion";
    for source in [
        "function f(): number { return null as number; } \
         export function got(): number { return 2; }",
        "function f(): number { return null!; } \
         export function got(): number { return 2; }",
    ] {
        let out = compile(source);
        let message = error_message(&out, "P0018");
        assert!(
            message.contains("a `null` value is asserted"),
            "{LABEL}: a `null` literal asserted to `number` must be refused with a message naming \
             the literal; got: {message}"
        );
    }
}

#[test]
fn a_locally_null_initialized_value_is_refused_instead_of_unwrapping() {
    const LABEL: &str = "rv10_local_null_assertion";
    for source in [
        "function f(): number { let z: number | null = null; return z as number; } \
         export function got(): number { return f() ?? 100; }",
        "function f(): number { let z: number | null = null; return z!; } \
         export function got(): number { return f() ?? 100; }",
    ] {
        let out = compile(source);
        let message = error_message(&out, "P0018");
        assert!(
            message.contains("`null` on every path"),
            "{LABEL}: a local initialized with a nullish literal and never assigned can only \
             assert a `null` value, so it must be refused instead of unwrapping `None` at runtime; \
             got: {message}"
        );
    }
}

#[test]
fn a_non_null_assertion_on_a_nullable_parameter_is_still_the_escape_hatch() {
    const LABEL: &str = "rv10_bang_escape_hatch";
    const SOURCE: &str = "function f(z: number | null): number { \
             if (z !== null) { return z!; } return 0; } \
         function h(z: number | null): number { \
             if (z === null) { return 0; } return z as number; } \
         export function got(): number { return f(5) + h(null); }";
    assert_eq!(
        node_number(LABEL, SOURCE),
        5.0,
        "{LABEL}: node guards the unwrap, so both calls are safe"
    );
    run_got(LABEL, "rv10_bang_escape_hatch", SOURCE, 5.0);
}

#[test]
fn an_empty_async_promise_with_an_optional_payload_resolves_undefined() {
    const LABEL: &str = "rv10_async_absent_promise_payload";
    const SOURCE: &str = "export async function f(): Promise<number | undefined> {} \
         export function got(): number { return 7; }";
    let rust = rust_of(LABEL, SOURCE);
    let flat = compact(&rust);
    assert!(
        !flat.contains("unreachable"),
        "{LABEL}: an empty async body must resolve `undefined`, not emit an unreachable terminator; \
         got:\n{rust}"
    );
    assert!(
        flat.contains(
            "__ts_aot_promise_resolve_value::<Option<f64>>(::core::option::Option::None)"
        ),
        "{LABEL}: the absent promise payload must resolve `None`; got:\n{rust}"
    );
    let main = "use ts_aot_runtime::{Bump, Ctx, Host};\n\n\
         struct NoHost;\nimpl Host for NoHost {}\n\n\
         fn main() {\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx { arena: &bump, host: &host };\n    \
         let promise = ts_aot_runtime::__ts_aot_run_or_poll(rv10_async_absent_promise_payload::f(&ctx));\n    \
         let resolved = ts_aot_runtime::__ts_aot_await_value::<::core::option::Option<f64>>(&promise);\n    \
         assert_eq!(resolved, ::core::option::Option::None, \"the promise must resolve `undefined`\");\n}\n";
    let _ = run_generated_crate("rv10_async_absent_promise_payload", &rust, main);
}

#[test]
fn an_async_promise_with_an_optional_payload_and_a_body_resolves_undefined() {
    const LABEL: &str = "rv10_async_absent_promise_body";
    const SOURCE: &str = "export async function f(): Promise<number | undefined> { \
             const x: number = 1; } \
         export function got(): number { return 7; }";
    let rust = rust_of(LABEL, SOURCE);
    let flat = compact(&rust);
    assert!(
        !flat.contains("unreachable"),
        "{LABEL}: the async body completes, so it must resolve `undefined`; got:\n{rust}"
    );
    assert!(
        flat.contains(
            "__ts_aot_promise_resolve_value::<Option<f64>>(::core::option::Option::None)"
        ),
        "{LABEL}: the absent promise payload must resolve `None`; got:\n{rust}"
    );
    check_generated_crate("rv10_async_absent_promise_body", &rust);
}

#[test]
fn a_literal_argument_before_a_class_argument_compiles_and_runs() {
    const LABEL: &str = "rv10_literal_before_class_arg";
    const SOURCE: &str = "class C { a: number = 5; } \
         function g(c: boolean, o: C): number { return o.a; } \
         export function got(): number { return g(true, new C()); }";
    assert_eq!(
        node_number(LABEL, SOURCE),
        5.0,
        "{LABEL}: node must return 5"
    );
    let rust = rust_of(LABEL, SOURCE);
    let flat = compact(&rust);
    assert!(
        !flat.contains(":C=true"),
        "{LABEL}: a boolean argument must never be hoisted with another argument's type; \
         got:\n{rust}"
    );
    run_got(LABEL, "rv10_literal_before_class_arg", SOURCE, 5.0);
}

#[test]
fn a_literal_argument_before_a_class_and_a_number_argument_compiles_and_runs() {
    const LABEL: &str = "rv10_literal_before_class_and_number";
    const SOURCE: &str = "class C { a: number = 5; } \
         function g(c: boolean, o: C, n: number): number { return o.a + n; } \
         export function got(): number { return g(true, new C(), 1); }";
    assert_eq!(
        node_number(LABEL, SOURCE),
        6.0,
        "{LABEL}: node must return 6"
    );
    run_got(LABEL, "rv10_literal_before_class_and_number", SOURCE, 6.0);
}

#[test]
fn boolean_arguments_before_an_array_argument_compile_and_run() {
    const LABEL: &str = "rv10_booleans_before_array";
    const SOURCE: &str = "function g(b: boolean, c: boolean, a: number[]): number { return a.length; } \
         export function got(): number { return g(true, false, [1, 2]); }";
    assert_eq!(
        node_number(LABEL, SOURCE),
        2.0,
        "{LABEL}: node must return 2"
    );
    run_got(LABEL, "rv10_booleans_before_array", SOURCE, 2.0);
}

#[test]
fn a_number_argument_before_an_array_argument_still_works() {
    const LABEL: &str = "rv10_number_before_array";
    const SOURCE: &str = "function g(n: number, a: number[]): number { return a.length + n; } \
         export function got(): number { return g(7, [1, 2]); }";
    assert_eq!(
        node_number(LABEL, SOURCE),
        9.0,
        "{LABEL}: node must return 9"
    );
    run_got(LABEL, "rv10_number_before_array", SOURCE, 9.0);
}

#[test]
fn an_array_argument_before_a_boolean_argument_still_works() {
    const LABEL: &str = "rv10_array_before_boolean";
    const SOURCE: &str = "function g(a: number[], b: boolean): number { return a.length; } \
         export function got(): number { return g([1, 2], true); }";
    assert_eq!(
        node_number(LABEL, SOURCE),
        2.0,
        "{LABEL}: node must return 2"
    );
    run_got(LABEL, "rv10_array_before_boolean", SOURCE, 2.0);
}

#[test]
fn a_pure_argument_is_still_read_before_a_later_mutating_argument() {
    const LABEL: &str = "rv10_pure_argument_order";
    const SOURCE: &str = "function g(x: number, y: number): number { return x * 10 + y; } \
         export function got(): number { let x = 1; const r = g(x, x++); return r; }";
    assert_eq!(
        node_number(LABEL, SOURCE),
        11.0,
        "{LABEL}: node reads `x` as 1 before `x++` mutates it"
    );
    run_got(LABEL, "rv10_pure_argument_order", SOURCE, 11.0);
}
