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
        "ts_aot_fx_rv11_{}_{}_{}",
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

const FINALLY_RETURNS_IN_A_CASE: &str = "function f(x: number): number | null { \
     switch (x) { case 1: try { break; } finally { return 4; } default: return 4; } } \
     export function got(): number { return f(1) ?? 100; }";

const FINALLY_RETURNS_IN_A_CASE_UNDEFINED: &str = "function f(x: number): number | undefined { \
     switch (x) { case 1: try { break; } finally { return 4; } default: return 4; } } \
     export function got(): number { return f(1) ?? 100; }";

const FINALLY_BREAK_OVERRIDES_A_RETURN: &str = "function f(x: number, c: boolean): number | undefined { \
     switch (x) { case 1: try { return 11; } finally { if (c) { break; } } default: return 4; } } \
     export function got(): number { return (f(1, true) ?? 100) + (f(1, false) ?? 100); }";

const UNREACHABLE_CATCH_BREAK: &str = "function f(x: number): number | null { \
     switch (x) { case 1: try {} catch { break; } return 11; default: return 4; } } \
     export function got(): number { return f(1) ?? 100; }";

const EMPTY_FINALLY_KEEPS_THE_BREAK: &str = "function f(x: number): number | undefined { \
     switch (x) { case 1: try { break; } finally { } default: return 4; } } \
     export function got(): number { return f(1) ?? 100; }";

const EMPTY_FINALLY_KEEPS_THE_BREAK_NULL: &str = "function f(x: number): number | null { \
     switch (x) { case 1: try { break; } finally { } default: return 4; } } \
     export function got(): number { return f(1) ?? 100; }";

const FINALLY_BREAKS_ON_EVERY_PATH: &str = "function f(x: number, c: boolean): number | null { \
     switch (x) { case 1: try { break; } finally { if (c) { break; } } default: return 4; } } \
     export function got(): number { return (f(1, true) ?? 100) + (f(1, false) ?? 100); }";

const FINALLY_THROWS: &str = "function f(x: number): number | null { \
     switch (x) { case 1: try { break; } finally { throw 1; } default: return 4; } } \
     export function got(): number { return f(1) ?? 100; }";

const REACHABLE_BREAK_WITH_A_NULL_ONLY_PAYLOAD: &str = "function f(x: number, c: boolean): number | null { \
     switch (x) { case 1: if (c) { break; } case 2: return 1; default: return 2; } } \
     export function got(): number { return (f(1, true) ?? 100) + (f(1, false) ?? 100); }";

#[test]
fn a_finally_that_always_returns_discards_the_try_break() {
    for (label, source) in [
        ("rv11_finally_returns_null", FINALLY_RETURNS_IN_A_CASE),
        (
            "rv11_finally_returns_undefined",
            FINALLY_RETURNS_IN_A_CASE_UNDEFINED,
        ),
    ] {
        assert_eq!(
            node_number(label, source),
            4.0,
            "{label}: node must return 4 because the finally overrides the try's break"
        );
        let rust = rust_of(label, source);
        assert!(
            !has_absent_terminator(&rust),
            "{label}: every path returns 4, so the function cannot complete and must not emit an \
             absent-value terminator; got:\n{rust}"
        );
        let _ = run_generated_crate(label, &rust, &generated_main(label, 4.0));
    }
}

#[test]
fn a_finally_break_that_overrides_a_try_return_keeps_the_current_flow() {
    const LABEL: &str = "rv11_finally_break_overrides_return";
    assert_eq!(
        node_number(LABEL, FINALLY_BREAK_OVERRIDES_A_RETURN),
        111.0,
        "{LABEL}: node must see the finally's reachable break leave the switch and `f` return \
         undefined, while the other path returns 11"
    );
    let rust = rust_of(LABEL, FINALLY_BREAK_OVERRIDES_A_RETURN);
    assert!(
        has_absent_terminator(&rust),
        "{LABEL}: the finally can still break on one path, so `f` can complete with `undefined` \
         and must keep the absent-value terminator; got:\n{rust}"
    );
    let _ = run_generated_crate(LABEL, &rust, &generated_main(LABEL, 111.0));
}

#[test]
fn a_catch_break_that_cannot_run_does_not_complete_the_case() {
    const LABEL: &str = "rv11_unreachable_catch_break";
    assert_eq!(
        node_number(LABEL, UNREACHABLE_CATCH_BREAK),
        11.0,
        "{LABEL}: an empty try body cannot throw, so the catch cannot break the switch and `f` \
         returns 11"
    );
    let rust = rust_of(LABEL, UNREACHABLE_CATCH_BREAK);
    assert!(
        !has_absent_terminator(&rust),
        "{LABEL}: the unreachable catch break must not count as completion; got:\n{rust}"
    );
    let _ = run_generated_crate(LABEL, &rust, &generated_main(LABEL, 11.0));
}

#[test]
fn a_break_that_survives_an_empty_finally_still_completes_the_switch() {
    const LABEL: &str = "rv11_empty_finally_keeps_break";
    assert_eq!(
        node_number(LABEL, EMPTY_FINALLY_KEEPS_THE_BREAK),
        100.0,
        "{LABEL}: node must see the break leave the switch and `f` return undefined"
    );
    let rust = rust_of(LABEL, EMPTY_FINALLY_KEEPS_THE_BREAK);
    assert!(
        has_absent_terminator(&rust),
        "{LABEL}: the try's break survives an empty finally, so `f` completes with `undefined`; \
         got:\n{rust}"
    );
    let _ = run_generated_crate(LABEL, &rust, &generated_main(LABEL, 100.0));
    assert_refused_with_p0025(
        "rv11_empty_finally_keeps_break_null",
        EMPTY_FINALLY_KEEPS_THE_BREAK_NULL,
        100.0,
    );
}

#[test]
fn a_finally_that_breaks_on_every_path_still_completes_the_switch() {
    assert_refused_with_p0025(
        "rv11_finally_breaks_every_path",
        FINALLY_BREAKS_ON_EVERY_PATH,
        200.0,
    );
}

#[test]
fn a_finally_that_throws_discards_the_try_break() {
    const LABEL: &str = "rv11_finally_throws";
    let node = node_stdout(LABEL, FINALLY_THROWS);
    assert!(
        !node.status.success(),
        "{LABEL}: node must let the finally's `throw 1` escape;\nstdout:\n{}",
        String::from_utf8_lossy(&node.stdout)
    );
    let node_stderr = String::from_utf8_lossy(&node.stderr);
    assert!(
        node_stderr.lines().any(|line| line.trim() == "1"),
        "{LABEL}: node must report the thrown `1`; got stderr:\n{node_stderr}"
    );
    let rust = rust_of(LABEL, FINALLY_THROWS);
    assert!(
        !has_absent_terminator(&rust),
        "{LABEL}: the finally throws on every path, so the try's break is discarded and the \
         function cannot complete; got:\n{rust}"
    );
    let main = format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\n\
         struct NoHost;\nimpl Host for NoHost {{}}\n\n\
         fn main() {{\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    \
         match {LABEL}::got(&ctx) {{\n        Err(value) => assert_eq!(value, 1.0),\n        \
         Ok(_) => panic!(\"the finally must throw\"),\n    }}\n}}\n"
    );
    let _ = run_generated_crate(LABEL, &rust, &main);
}

#[test]
fn a_reachable_break_with_a_null_only_payload_is_still_refused() {
    assert_refused_with_p0025(
        "rv11_reachable_break_null_only",
        REACHABLE_BREAK_WITH_A_NULL_ONLY_PAYLOAD,
        101.0,
    );
}
