use std::sync::atomic::{AtomicU64, Ordering};

use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};
use ts_aot_test_support::run_generated_crate_output;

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

fn node_stdout(label: &str, source: &str, tail: &str) -> String {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_rv1_backend_{}_{}_{}",
        std::process::id(),
        label,
        counter
    ));
    std::fs::create_dir(&dir).expect("create the node fixture directory exclusively");
    let file = dir.join("fixture.ts");
    std::fs::write(&file, format!("{source}\n{tail}\n")).expect("write the node fixture");
    let output = std::process::Command::new("node")
        .arg("--experimental-strip-types")
        .arg(&file)
        .output()
        .expect("run node --experimental-strip-types");
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        output.status.success(),
        "{label}: node --experimental-strip-types must run the fixture;\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn node_got(label: &str, source: &str) -> String {
    node_stdout(label, source, "console.log(String(got()));")
}

fn js_number_helper() -> &'static str {
    "fn __js_number(value: f64) -> String {\n    \
     if value.is_nan() { return \"NaN\".to_owned(); }\n    \
     if value == f64::INFINITY { return \"Infinity\".to_owned(); }\n    \
     if value == f64::NEG_INFINITY { return \"-Infinity\".to_owned(); }\n    \
     if value == 0.0 { return \"0\".to_owned(); }\n    \
     format!(\"{}\", value)\n}\n"
}

fn sync_main(package: &str) -> String {
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\
         struct NoHost;\nimpl Host for NoHost {{}}\n\
         {}\
         fn main() {{\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    \
         println!(\"got={{}}\", __js_number({package}::got(&ctx)));\n}}\n",
        js_number_helper()
    )
}

fn crate_stdout(label: &str, out: &DriverOutput, main: &str) -> String {
    let rust = out
        .rust_source
        .as_deref()
        .expect("an accepted source must emit rust");
    let output = run_generated_crate_output(label, rust, main);
    assert!(
        output.status.success(),
        "{label}: the generated crate must build and run;\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn got_line(label: &str, stdout: &str) -> String {
    stdout
        .lines()
        .find(|line| line.starts_with("got="))
        .unwrap_or_else(|| panic!("{label}: missing `got=` line in stdout:\n{stdout}"))
        .to_owned()
}

fn assert_got_matches_node(label: &str, source: &str) {
    let node = node_got(label, source);
    let out = compile(source);
    assert!(
        !out.has_errors(),
        "{label}: the AOT compiler must accept this source; got {:?}",
        out.diagnostics
    );
    let stdout = crate_stdout(label, &out, &sync_main(label));
    assert_eq!(
        got_line(label, &stdout),
        format!("got={node}"),
        "{label}: the generated crate must produce the Node value"
    );
}

#[test]
fn an_unannotated_local_holding_a_division_keeps_the_js_number() {
    for (label, source) in [
        (
            "rv1_div_local",
            "export function got(): number { const a = 7 / 2; return a; }",
        ),
        (
            "rv1_div_local_thirds",
            "export function got(): number { const a = 7 / 3; return a; }",
        ),
        (
            "rv1_div_local_parent",
            "export function got(): number { const a = 7 / 2; return a + 1; }",
        ),
        (
            "rv1_div_local_huge",
            "export function got(): number { const a = 1e308 / 1e-308; return a; }",
        ),
    ] {
        assert_got_matches_node(label, source);
    }
}

#[test]
fn an_unannotated_local_holding_a_negated_division_keeps_the_js_number() {
    for (label, source) in [
        (
            "rv1_div_local_left_negated",
            "export function got(): number { const a = -7 / 2; return a; }",
        ),
        (
            "rv1_div_local_right_negated",
            "export function got(): number { const a = 7 / -2; return a; }",
        ),
    ] {
        assert_got_matches_node(label, source);
    }
}

#[test]
fn an_unannotated_local_holding_a_modulo_keeps_its_current_result() {
    for (label, source) in [
        (
            "rv1_mod_local",
            "export function got(): number { const a = 7 % 2; return a; }",
        ),
        (
            "rv1_mod_local_three",
            "export function got(): number { const a = 7 % 3; return a; }",
        ),
    ] {
        assert_got_matches_node(label, source);
    }
}

#[test]
fn a_bitwise_truncated_division_local_still_reports_an_int32() {
    assert_got_matches_node(
        "rv1_div_local_bitand",
        "export function got(): number { const a = 7 / 2 | 0; return a; }",
    );
}

#[test]
fn an_optional_return_that_falls_through_yields_the_absent_value() {
    for (label, source) in [
        (
            "rv1_absent_null",
            "function absent(): number | null { }\n\
             export function got(): number { return absent() ?? 7; }",
        ),
        (
            "rv1_absent_undefined",
            "function absent(): number | undefined { }\n\
             export function got(): number { return absent() ?? 7; }",
        ),
        (
            "rv1_absent_string",
            "function absent(): string | null { }\n\
             export function got(): number { const s = absent() ?? \"x\"; return s === \"x\" ? 1 : 0; }",
        ),
        (
            "rv1_absent_branch",
            "function pick(c: boolean): number | null { if (c) { return 1; } }\n\
             export function got(): number { return (pick(true) ?? 7) + (pick(false) ?? 9); }",
        ),
    ] {
        assert_got_matches_node(label, source);
    }
}

#[test]
fn a_closure_with_an_optional_return_that_falls_through_yields_the_absent_value() {
    for (label, source) in [
        (
            "rv1_absent_closure",
            "export function got(): number { const f = (): number | null => { }; \
             return f() ?? 7; }",
        ),
        (
            "rv1_absent_closure_undefined",
            "export function got(): number { const f = (): number | undefined => { }; \
             return f() ?? 7; }",
        ),
        (
            "rv1_absent_closure_branch",
            "export function got(): number { const c = false; \
             const f = (): number | null => { if (c) { return 1; } }; return f() ?? 7; }",
        ),
        (
            "rv1_absent_closure_explicit",
            "export function got(): number { const c = true; \
             const f = (): number | null => { if (c) { return 1; } }; return f() ?? 7; }",
        ),
    ] {
        assert_got_matches_node(label, source);
    }
}

#[test]
fn a_null_only_optional_that_falls_through_is_undefined_at_its_call_site() {
    for (label, source) in [
        (
            "rv1_absent_null_undefined_check",
            "function absent(): number | null { }\n\
             export function got(): number { const v = absent(); return v === undefined ? 1 : 2; }",
        ),
        (
            "rv1_absent_null_null_check",
            "function absent(): number | null { }\n\
             export function got(): number { const v = absent(); return v === null ? 2 : 1; }",
        ),
        (
            "rv1_absent_null_typeof",
            "function absent(): number | null { }\n\
             export function got(): number { const v = absent(); \
             return typeof v === \"undefined\" ? 1 : 2; }",
        ),
        (
            "rv1_absent_null_branch",
            "function pick(c: boolean): number | null { if (c) { return 1; } }\n\
             export function got(): number { return pick(false) === undefined ? 1 : 2; }",
        ),
        (
            "rv1_absent_null_closure_undefined_check",
            "export function got(): number { const f = (): number | null => { }; \
             return f() === undefined ? 1 : 2; }",
        ),
        (
            "rv1_absent_null_closure_null_check",
            "export function got(): number { const f = (): number | null => { }; \
             return f() === null ? 2 : 1; }",
        ),
        (
            "rv1_absent_null_closure_typeof",
            "export function got(): number { const f = (): number | null => { }; \
             const v = f(); return typeof v === \"undefined\" ? 1 : 2; }",
        ),
        (
            "rv1_absent_undefined_typeof",
            "function absent(): number | undefined { }\n\
             export function got(): number { const v = absent(); \
             return typeof v === \"undefined\" ? 1 : 2; }",
        ),
    ] {
        assert_got_matches_node(label, source);
    }
}

#[test]
fn a_null_only_optional_that_may_also_return_null_and_falls_through_is_refused() {
    let out = compile(
        "function mayReturnNull(c: boolean): number | null { if (c) { return null; } }\n\
         export function got(): number { const v = mayReturnNull(false); \
         return v === null ? 2 : 1; }",
    );
    assert!(
        out.has_errors(),
        "`mayReturnNull` can complete without a value, where JavaScript yields `undefined`, and \
         can also return `null`; the AOT target stores both as one `Option::None`, so the program \
         cannot be represented and must be refused instead of reading the absent `undefined` as \
         `null`; got {:?}",
        out.diagnostics
    );
    assert!(
        out.diagnostics.iter().any(|d| d.code.as_str() == "P0025"
            && d.message.contains("cannot be told apart from `null`")),
        "the refusal must explain the representation limit; got {:?}",
        out.diagnostics
    );
    assert!(
        out.diagnostics
            .iter()
            .all(|d| !d.message.contains("not yet implemented")),
        "the refusal must name the absent-value problem instead of the generic emission \
         placeholder; got {:?}",
        out.diagnostics
    );
}

#[test]
fn a_void_return_that_falls_through_is_still_accepted() {
    let out = compile("export function got(): void { }");
    assert!(
        !out.has_errors(),
        "a void fallthrough must stay accepted; got {:?}",
        out.diagnostics
    );
    let main = "use ts_aot_runtime::{Bump, Ctx, Host};\n\
                struct NoHost;\nimpl Host for NoHost {}\n\
                fn main() {\n    let host = NoHost;\n    let bump = Bump::new();\n    \
                let ctx = Ctx { arena: &bump, host: &host };\n    \
                rv1_void_fallthrough::got(&ctx);\n    println!(\"got=ok\");\n}\n";
    let stdout = crate_stdout("rv1_void_fallthrough", &out, main);
    assert!(stdout.contains("got=ok"), "got stdout:\n{stdout}");
}

#[test]
fn a_non_optional_return_that_falls_through_stays_unrepresentable() {
    let out = compile("export function got(): number { }");
    assert!(
        !out.has_errors(),
        "the compiler must still accept the source; got {:?}",
        out.diagnostics
    );
    let rust = out.rust_source.expect("an accepted source must emit rust");
    assert!(
        rust.contains("unreachable"),
        "a `number`-returning fallthrough has no absent representation and must keep the \
         existing terminator; got:\n{rust}"
    );
}

fn diagnostic_message(out: &DriverOutput, code: &str, label: &str) -> String {
    out.diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code.as_str() == code)
        .unwrap_or_else(|| {
            panic!(
                "{label}: expected a {code} diagnostic; got {:?}",
                out.diagnostics
            )
        })
        .message
        .clone()
}

#[test]
fn a_body_that_always_terminates_keeps_its_null_only_optional_return() {
    for (label, source) in [
        (
            "rv1_terminal_if_else",
            "function f(c: boolean): number | null { if (c) { return 1; } else { return 2; } }\n\
             export function got(): number { return (f(true) ?? 100) + (f(false) ?? 100); }",
        ),
        (
            "rv1_terminal_try_catch",
            "function f(c: boolean): number | null { try { return 1; } catch { return 2; } }\n\
             export function got(): number { return (f(true) ?? 100) + (f(false) ?? 100); }",
        ),
        (
            "rv1_terminal_switch",
            "function f(c: number): number | null { switch (c) { case 1: return 1; default: return 2; } }\n\
             export function got(): number { return (f(1) ?? 100) + (f(2) ?? 100); }",
        ),
        (
            "rv1_terminal_try_finally",
            "function f(c: boolean): number | null { try { return 1; } finally { } }\n\
             export function got(): number { return (f(true) ?? 100) + (f(false) ?? 100); }",
        ),
        (
            "rv1_terminal_try_finally_null",
            "function f(c: boolean): number | null { try { return 1; } finally { if (c) { return null; } } }\n\
             export function got(): number { return (f(true) === null ? 100 : 1) + (f(false) === null ? 100 : 1); }",
        ),
    ] {
        assert_got_matches_node(label, source);
    }
}

#[test]
fn a_computed_return_value_does_not_block_the_optional_widening() {
    for (label, source) in [
        (
            "rv1_computed_arithmetic",
            "function f(c: boolean): number | null { if (c) { return 1 + 2; } }\n\
             export function got(): number { return (f(true) ?? 100) + (f(false) ?? 100); }",
        ),
        (
            "rv1_computed_ternary",
            "function f(c: boolean, d: boolean): number | null { if (c) { return d ? 1 : 2; } }\n\
             export function got(): number { return (f(true, true) ?? 100) + (f(true, false) ?? 100) \
             + (f(false, true) ?? 100); }",
        ),
    ] {
        assert_got_matches_node(label, source);
    }
}

#[test]
fn a_null_capable_return_value_still_blocks_the_optional_widening() {
    for (label, source) in [
        (
            "rv1_null_capable_call",
            "function maybe(): number | null { if (1 > 0) { return null; } return 1; }\n\
             function f(c: boolean): number | null { if (c) { return maybe(); } }\n\
             export function got(): number { return (f(true) ?? 100) + (f(false) ?? 100); }",
        ),
        (
            "rv1_null_capable_local",
            "let x: number | null = null;\n\
             function f(c: boolean): number | null { if (c) { return x; } }\n\
             export function got(): number { return (f(true) ?? 100) + (f(false) ?? 100); }",
        ),
        (
            "rv1_null_capable_ternary",
            "let x: number = 1;\n\
             function f(c: boolean): number | null { if (c) { return c ? null : x; } }\n\
             export function got(): number { return (f(true) ?? 100) + (f(false) ?? 100); }",
        ),
    ] {
        let out = compile(source);
        let message = diagnostic_message(&out, "P0025", label);
        assert!(
            message.contains("cannot be told apart from `null`"),
            "{label}: a return value that may be `null` must keep the honest refusal; got: {message}"
        );
        assert!(
            out.rust_source.is_none(),
            "{label}: a refused source must not emit rust; got:\n{}",
            out.rust_source.unwrap_or_default()
        );
    }
}

#[test]
fn an_async_fallthrough_with_a_null_only_promise_payload_is_refused() {
    for (label, source) in [
        (
            "rv1_async_null_payload",
            "async function f(): Promise<number | null> { }\n\
             export function got(): number { return 5; }",
        ),
        (
            "rv1_async_null_payload_awaited",
            "async function f(): Promise<number | null> { }\n\
             export async function got(): Promise<number> { const v = await f(); \
             return v === null ? 100 : 7; }",
        ),
    ] {
        let out = compile(source);
        let message = diagnostic_message(&out, "P0025", label);
        assert!(
            message.contains("promise payload"),
            "{label}: the async refusal must name the promise payload problem; got: {message}"
        );
        assert!(
            message.contains("cannot be told apart from `null`"),
            "{label}: the async refusal must explain the representation limit; got: {message}"
        );
        assert!(
            out.rust_source.is_none(),
            "{label}: a refused source must not emit rust; got:\n{}",
            out.rust_source.unwrap_or_default()
        );
    }
}

#[test]
fn a_fn_value_with_a_mismatched_absent_kind_is_refused_with_the_absent_kind_named() {
    for (label, source) in [
        (
            "rv1_fn_value_local",
            "function absent(): number | null { }\n\
             class H { run(): number { const g: () => number | null = absent; return g() ?? 7; } }\n\
             export function got(): number { return new H().run(); }",
        ),
        (
            "rv1_fn_value_parameter",
            "function absent(): number | null { }\n\
             function h(g: () => number | null): number { return g() ?? 7; }\n\
             export function got(): number { return h(absent); }",
        ),
        (
            "rv1_fn_value_field",
            "function absent(): number | null { }\n\
             class C { g: () => number | null = absent; }\n\
             export function got(): number { return new C().g() ?? 7; }",
        ),
    ] {
        let out = compile(source);
        let message = diagnostic_message(&out, "E0422", label);
        assert!(
            message.contains("disagree about the absent value"),
            "{label}: the refusal must name the absent-kind disagreement; got: {message}"
        );
        assert!(
            message.contains("absent kind"),
            "{label}: the refusal must explain how to reconcile the absent kinds; got: {message}"
        );
        assert!(
            out.rust_source.is_none(),
            "{label}: a refused source must not emit rust; got:\n{}",
            out.rust_source.unwrap_or_default()
        );
    }
}

#[test]
fn a_fn_value_with_a_matching_absent_kind_is_accepted() {
    for (label, source) in [
        (
            "rv1_fn_value_undefined",
            "function absent(): number | undefined { }\n\
             class H { run(): number { const g: () => number | undefined = absent; return g() ?? 7; } }\n\
             export function got(): number { return new H().run(); }",
        ),
        (
            "rv1_fn_value_null_with_value",
            "function value(): number | null { return 1; }\n\
             class H { run(): number { const g: () => number | null = value; return g() ?? 7; } }\n\
             export function got(): number { return new H().run(); }",
        ),
    ] {
        assert_got_matches_node(label, source);
    }
}
