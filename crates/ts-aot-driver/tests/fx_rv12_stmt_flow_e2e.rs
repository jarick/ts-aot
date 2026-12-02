use std::sync::atomic::{AtomicU64, Ordering};

use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};
use ts_aot_test_support::run_generated_crate;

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

fn node_stdout(label: &str, source: &str) -> std::process::Output {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_fx_rv12_{}_{}_{}",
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

fn rust_of(label: &str, source: &str) -> String {
    let out = compile(source);
    assert!(
        !out.has_errors(),
        "{label}: the AOT compiler must accept this source; got {:?}",
        out.diagnostics
    );
    out.rust_source
        .expect("emit-rust must populate rust_source")
}

fn compact(rust: &str) -> String {
    rust.chars().filter(|c| !c.is_whitespace()).collect()
}

fn has_absent_terminator(rust: &str) -> bool {
    compact(rust).contains("return::core::option::Option::None;")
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

fn error_message(out: &DriverOutput, code: &str, label: &str) -> String {
    out.diagnostics
        .errors()
        .find(|diagnostic| diagnostic.code.as_str() == code)
        .unwrap_or_else(|| {
            panic!(
                "{label}: expected a {code} error; got {:?}",
                out.diagnostics
            )
        })
        .message
        .clone()
}

fn assert_refused_with_p0025(label: &str, source: &str, expected: f64) {
    assert_eq!(
        node_number(label, source),
        expected,
        "{label}: node --experimental-strip-types must print {expected}"
    );
    let out = compile(source);
    let message = error_message(&out, "P0025", label);
    assert!(
        message.contains("cannot be told apart from `null`"),
        "{label}: the refusal must explain the representation limit; got: {message}"
    );
    assert!(
        out.rust_source.is_none(),
        "{label}: a refused source must not emit rust; got:\n{}",
        out.rust_source.unwrap_or_default()
    );
}

fn run_got(label: &str, source: &str, expected: f64) {
    assert_eq!(
        node_number(label, source),
        expected,
        "{label}: node --experimental-strip-types must print {expected}"
    );
    let rust = rust_of(label, source);
    let _ = run_generated_crate(label, &rust, &generated_main(label, expected));
}

const RETURNING_TRY_WITH_A_BREAKING_CATCH: &str = "function f(x: number): number | null { \
     switch (x) { case 1: try { return 11; } catch { break; } default: return 4; } } \
     export function got(): number { return f(1) ?? 100; }";

const RETURNING_TRY_WITH_A_BREAKING_CATCH_UNDEFINED: &str = "function f(x: number): number | undefined { \
     switch (x) { case 1: try { return 11; } catch { break; } default: return 4; } } \
     export function got(): number { return f(1) ?? 100; }";

const CLOSURE_RETURNING_TRY_WITH_A_BREAKING_CATCH: &str = "export function got(): number { \
     const g = (): number | null => { switch (1) { case 1: try { return 11; } catch { break; } default: return 4; } }; \
     return g() ?? 100; }";

const MODULE_CLOSURE_RETURNING_TRY_WITH_A_BREAKING_CATCH: &str = "const g = (): number | null => { \
     switch (1) { case 1: try { return 11; } catch { break; } default: return 4; } }; \
     export function got(): number { return g() ?? 100; }";

const REACHABLE_CATCH_BREAK: &str = "function f(x: number): number | null { \
     switch (x) { case 1: try { break; } catch { } default: return 4; } } \
     export function got(): number { return f(1) ?? 100; }";

const REACHABLE_BREAK_WITH_AN_EMPTY_FINALLY: &str = "function f(x: number): number | null { \
     switch (x) { case 1: try { break; } finally { } default: return 4; } } \
     export function got(): number { return f(1) ?? 100; }";

const THROWING_TRY_WITH_A_BREAKING_CATCH: &str = "function f(x: number, c: boolean): number | null { \
     switch (x) { case 1: try { if (c) { throw 1; } return 11; } catch { break; } default: return 4; } } \
     export function got(): number { return (f(1, true) ?? 100) + (f(1, false) ?? 100); }";

const CALLING_TRY_WITH_A_BREAKING_CATCH: &str = "function h(): number { return 1; } \
     function f(x: number): number | null { \
     switch (x) { case 1: try { return h(); } catch { break; } default: return 4; } } \
     export function got(): number { return f(1) ?? 100; }";

const INFINITE_FINALLY_WHILE: &str = "function f(x: number): number | null { \
     switch (x) { case 1: try { break; } finally { while (true) {} } default: return 4; } } \
     export function got(): number { return f(0) ?? 100; }";

const INFINITE_FINALLY_FOR: &str = "function f(x: number): number | null { \
     switch (x) { case 1: try { break; } finally { for (;;) {} } default: return 4; } } \
     export function got(): number { return f(0) ?? 100; }";

const INFINITE_FINALLY_WHILE_UNDEFINED: &str = "function f(x: number): number | undefined { \
     switch (x) { case 1: try { break; } finally { while (true) {} } default: return 4; } } \
     export function got(): number { return f(0) ?? 100; }";

const INFINITE_FINALLY_CONTINUE: &str = "function f(x: number): number | null { \
     switch (x) { case 1: try { break; } finally { while (true) { continue; } } default: return 4; } } \
     export function got(): number { return f(0) ?? 100; }";

const BREAKING_FINALLY_WHILE: &str = "function f(x: number): number | null { \
     switch (x) { case 1: try { break; } finally { while (true) { break; } } default: return 4; } } \
     export function got(): number { return f(1) ?? 100; }";

const CONDITIONAL_BREAK_IN_FINALLY_WHILE: &str = "function f(x: number, c: boolean): number | null { \
     switch (x) { case 1: try { break; } finally { while (true) { if (c) { break; } } } default: return 4; } } \
     export function got(): number { return f(1, true) ?? 100; }";

const ORDINARY_FINALLY_WHILE: &str = "function f(x: number, c: boolean): number | null { \
     switch (x) { case 1: try { break; } finally { while (c) { break; } } default: return 4; } } \
     export function got(): number { return (f(1, true) ?? 100) + (f(1, false) ?? 100); }";

const LOOP_WHOSE_TRY_ALWAYS_RETURNS: &str = "function f(c: boolean): number | null { \
     if (c) { return null; } \
     while (true) { try { return 11; } catch { break; } } } \
     export function got(): number { return f(false) ?? 100; }";

const LOOP_WHOSE_TRY_ALWAYS_RETURNS_UNDEFINED: &str = "function f(c: boolean): number | undefined { \
     if (c) { return undefined; } \
     while (true) { try { return 11; } catch { break; } } } \
     export function got(): number { return f(false) ?? 100; }";

const LOOP_WHOSE_TRY_BREAKS_UNDER_A_RETURNING_FINALLY: &str = "function f(): number | null { \
     while (true) { try { break; } finally { return 4; } } } \
     export function got(): number { return f() ?? 100; }";

const LOOP_WHOSE_TRY_BREAKS_UNDER_A_THROWING_FINALLY: &str = "function f(): number | null { \
     while (true) { try { break; } finally { throw 1; } } } \
     export function got(): number { return f() ?? 100; }";

#[test]
fn a_try_that_always_returns_a_non_throwing_value_cannot_reach_its_catch() {
    const LABEL: &str = "rv12_returning_try_catch_break";
    assert_eq!(
        node_number(LABEL, RETURNING_TRY_WITH_A_BREAKING_CATCH),
        11.0,
        "{LABEL}: `f(1)` returns 11 from inside the try, so the catch never runs"
    );
    let rust = rust_of(LABEL, RETURNING_TRY_WITH_A_BREAKING_CATCH);
    assert!(
        !has_absent_terminator(&rust),
        "{LABEL}: the unreachable catch break must not count as completion, so no absent-value \
         terminator may be emitted; got:\n{rust}"
    );
    let _ = run_generated_crate(LABEL, &rust, &generated_main(LABEL, 11.0));
}

#[test]
fn a_try_that_always_returns_a_non_throwing_value_is_not_refused_for_undefined_either() {
    const LABEL: &str = "rv12_returning_try_catch_break_undefined";
    let rust = rust_of(LABEL, RETURNING_TRY_WITH_A_BREAKING_CATCH_UNDEFINED);
    assert!(
        !has_absent_terminator(&rust),
        "{LABEL}: the unreachable catch break must not count as completion; got:\n{rust}"
    );
    run_got(LABEL, RETURNING_TRY_WITH_A_BREAKING_CATCH_UNDEFINED, 11.0);
}

#[test]
fn a_closure_whose_try_always_returns_cannot_reach_its_catch() {
    const LABEL: &str = "rv12_closure_returning_try_catch_break";
    let rust = rust_of(LABEL, CLOSURE_RETURNING_TRY_WITH_A_BREAKING_CATCH);
    assert!(
        !has_absent_terminator(&rust),
        "{LABEL}: the closure's unreachable catch break must not count as completion; got:\n{rust}"
    );
    run_got(LABEL, CLOSURE_RETURNING_TRY_WITH_A_BREAKING_CATCH, 11.0);
}

#[test]
fn a_module_closure_whose_try_always_returns_is_not_refused_for_absence() {
    const LABEL: &str = "rv12_module_closure_returning_try_catch_break";
    assert_eq!(
        node_number(LABEL, MODULE_CLOSURE_RETURNING_TRY_WITH_A_BREAKING_CATCH),
        11.0,
        "{LABEL}: `g()` returns 11 from inside the try, so the catch never runs"
    );
    let out = compile(MODULE_CLOSURE_RETURNING_TRY_WITH_A_BREAKING_CATCH);
    assert!(
        !out.diagnostics
            .errors()
            .any(|diagnostic| diagnostic.code.as_str() == "P0025"),
        "{LABEL}: the unreachable catch break must not produce a P0025 absence refusal; got {:?}",
        out.diagnostics
    );
    assert!(
        out.diagnostics.errors().any(|diagnostic| {
            diagnostic.code.as_str() == "E0300" && diagnostic.message.contains("arena-backed")
        }),
        "{LABEL}: the module-level closure is refused because its global storage is arena-backed, \
         so this fixture cannot require Rust output or a `got() == 11` run until that global form \
         is supported; got {:?}",
        out.diagnostics
    );
}

#[test]
fn a_reachable_catch_break_is_still_refused() {
    assert_refused_with_p0025("rv12_reachable_catch_break", REACHABLE_CATCH_BREAK, 100.0);
}

#[test]
fn a_break_that_survives_an_empty_finally_is_still_refused() {
    assert_refused_with_p0025(
        "rv12_reachable_break_empty_finally",
        REACHABLE_BREAK_WITH_AN_EMPTY_FINALLY,
        100.0,
    );
}

#[test]
fn a_throwing_try_body_keeps_its_catch_reachable() {
    assert_refused_with_p0025(
        "rv12_throwing_try_catch_break",
        THROWING_TRY_WITH_A_BREAKING_CATCH,
        111.0,
    );
}

#[test]
fn a_call_in_the_try_body_keeps_its_catch_reachable() {
    assert_refused_with_p0025(
        "rv12_calling_try_catch_break",
        CALLING_TRY_WITH_A_BREAKING_CATCH,
        1.0,
    );
}

#[test]
fn an_infinite_finally_while_loop_discards_the_try_break() {
    const LABEL: &str = "rv12_infinite_finally_while";
    let rust = rust_of(LABEL, INFINITE_FINALLY_WHILE);
    assert!(
        !has_absent_terminator(&rust),
        "{LABEL}: a finally that never completes discards the try's break, so no absent-value \
         terminator may be emitted; got:\n{rust}"
    );
    run_got(LABEL, INFINITE_FINALLY_WHILE, 4.0);
}

#[test]
fn an_infinite_finally_for_loop_discards_the_try_break() {
    const LABEL: &str = "rv12_infinite_finally_for";
    let rust = rust_of(LABEL, INFINITE_FINALLY_FOR);
    assert!(
        !has_absent_terminator(&rust),
        "{LABEL}: a `for (;;)` finally that never completes discards the try's break; got:\n{rust}"
    );
    run_got(LABEL, INFINITE_FINALLY_FOR, 4.0);
}

#[test]
fn an_infinite_finally_continue_loop_discards_the_try_break() {
    const LABEL: &str = "rv12_infinite_finally_continue";
    let rust = rust_of(LABEL, INFINITE_FINALLY_CONTINUE);
    assert!(
        !has_absent_terminator(&rust),
        "{LABEL}: a `continue`-only loop never completes, so the try's break is discarded; \
         got:\n{rust}"
    );
    run_got(LABEL, INFINITE_FINALLY_CONTINUE, 4.0);
}

#[test]
fn an_infinite_finally_while_loop_is_not_refused_for_undefined_either() {
    const LABEL: &str = "rv12_infinite_finally_while_undefined";
    let rust = rust_of(LABEL, INFINITE_FINALLY_WHILE_UNDEFINED);
    assert!(
        !has_absent_terminator(&rust),
        "{LABEL}: a finally that never completes discards the try's break; got:\n{rust}"
    );
    run_got(LABEL, INFINITE_FINALLY_WHILE_UNDEFINED, 4.0);
}

#[test]
fn a_finally_loop_with_a_reachable_break_still_completes() {
    assert_refused_with_p0025("rv12_breaking_finally_while", BREAKING_FINALLY_WHILE, 100.0);
}

#[test]
fn a_finally_loop_with_a_conditional_break_still_completes() {
    assert_refused_with_p0025(
        "rv12_conditional_break_finally_while",
        CONDITIONAL_BREAK_IN_FINALLY_WHILE,
        100.0,
    );
}

#[test]
fn an_ordinary_finally_loop_still_completes() {
    assert_refused_with_p0025("rv12_ordinary_finally_while", ORDINARY_FINALLY_WHILE, 200.0);
}

#[test]
fn a_loop_whose_try_always_returns_is_not_refused_for_absence() {
    const LABEL: &str = "rv12_loop_returning_try_catch_break";
    run_got(LABEL, LOOP_WHOSE_TRY_ALWAYS_RETURNS, 11.0);
}

#[test]
fn a_loop_whose_try_always_returns_is_not_refused_for_undefined_either() {
    const LABEL: &str = "rv12_loop_returning_try_catch_break_undefined";
    let rust = rust_of(LABEL, LOOP_WHOSE_TRY_ALWAYS_RETURNS_UNDEFINED);
    assert_eq!(
        compact(&rust)
            .matches("::core::option::Option::None")
            .count(),
        1,
        "{LABEL}: only the literal `undefined` may resolve to `None`; the unreachable catch break \
         must not add a fallthrough terminator; got:\n{rust}"
    );
    run_got(LABEL, LOOP_WHOSE_TRY_ALWAYS_RETURNS_UNDEFINED, 11.0);
}

#[test]
fn a_loop_whose_try_breaks_under_a_returning_finally_does_not_complete() {
    const LABEL: &str = "rv12_loop_break_returning_finally";
    let rust = rust_of(LABEL, LOOP_WHOSE_TRY_BREAKS_UNDER_A_RETURNING_FINALLY);
    assert!(
        !has_absent_terminator(&rust),
        "{LABEL}: a finally that always returns discards the try's break; got:\n{rust}"
    );
    run_got(LABEL, LOOP_WHOSE_TRY_BREAKS_UNDER_A_RETURNING_FINALLY, 4.0);
}

#[test]
fn a_loop_whose_try_breaks_under_a_throwing_finally_does_not_complete() {
    const LABEL: &str = "rv12_loop_break_throwing_finally";
    let rust = rust_of(LABEL, LOOP_WHOSE_TRY_BREAKS_UNDER_A_THROWING_FINALLY);
    assert!(
        !compact(&rust).contains("::core::option::Option::None"),
        "{LABEL}: a finally that always throws discards the try's break, so no absent-value \
         terminator may be emitted; got:\n{rust}"
    );
}
