use std::time::{Duration, Instant};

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

fn node_output(label: &str, source: &str, expression: &str) -> String {
    let dir = std::env::temp_dir().join(format!("ts_aot_fx_esc7_{}_{label}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create the node fixture directory");
    let file = dir.join("fixture.ts");
    std::fs::write(&file, format!("{source}\nconsole.log({expression});\n"))
        .expect("write the node fixture");
    let output = std::process::Command::new("node")
        .arg("--experimental-strip-types")
        .arg(&file)
        .output()
        .expect("run node --experimental-strip-types");
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        output.status.success(),
        "node --experimental-strip-types must run the fixture;\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn node_number(label: &str, source: &str, expression: &str) -> f64 {
    let printed = node_output(label, source, expression);
    printed.parse::<f64>().unwrap_or_else(|_| {
        panic!("node --experimental-strip-types must print a number for `{expression}`; got:\n{printed}")
    })
}

fn run_generated(label: &str, package: &str, rust: &str, expected: f64) {
    let main = format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\n\
         struct NoHost;\nimpl Host for NoHost {{}}\n\n\
         fn main() {{\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    \
         assert_eq!({package}::got(&ctx), {expected:?}_f64, \"{label} must produce the value node \
         --experimental-strip-types produces\");\n    println!(\"ok\");\n}}\n"
    );
    let stdout = run_generated_crate(package, rust, &main);
    assert!(stdout.contains("ok"), "{label}: got stdout:\n{stdout}");
}

fn assert_initializer_matches_node(label: &str, package: &str, source: &str, expected: f64) {
    let printed = node_number(label, source, "got()");
    assert_eq!(
        printed, expected,
        "{label}: node --experimental-strip-types must print the documented value {expected}"
    );
    let out = compile(source);
    assert!(
        !out.has_errors(),
        "{label}: node returns {expected} here, but the AOT compiler refuses the initializer: {:?}",
        out.diagnostics
    );
    let rust = out.rust_source.expect("rust_source");
    run_generated(label, package, &rust, expected);
}

fn e0416<'a>(out: &'a DriverOutput, label: &str) -> &'a ts_aot_core::Diagnostic {
    let Some(diagnostic) = out
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code.as_str() == "E0416")
    else {
        panic!(
            "{label}: expected an E0416 diagnostic; got {:?}",
            out.diagnostics
        );
    };
    diagnostic
}

fn assert_refusal(label: &str, source: &str, message: &str) {
    let out = compile(source);
    let diagnostic = e0416(&out, label);
    assert!(
        diagnostic.message.contains(message),
        "{label}: the E0416 must say {message:?}; got: {}",
        diagnostic.message
    );
    assert!(
        out.rust_source.is_none(),
        "{label}: a refused source must not emit rust; got:\n{}",
        out.rust_source.unwrap_or_default()
    );
}

fn assert_node_value_and_refusal(label: &str, source: &str, expected: f64, message: &str) {
    let printed = node_number(label, source, "got()");
    assert_eq!(
        printed, expected,
        "{label}: node --experimental-strip-types must print {expected}"
    );
    assert_refusal(label, source, message);
}

fn compile_bounded(label: &str, source: &str, limit: Duration) -> DriverOutput {
    let (sender, receiver) = std::sync::mpsc::channel();
    let owned = source.to_owned();
    std::thread::spawn(move || {
        let start = Instant::now();
        let out = compile(&owned);
        let _ = sender.send((out, start.elapsed()));
    });
    let Ok((out, elapsed)) = receiver.recv_timeout(limit) else {
        panic!("{label}: the field-initializer walk must finish within {limit:?}; it did not");
    };
    println!("{label}: compiled in {elapsed:?}");
    out
}

fn nested_array_source(depth: usize) -> String {
    let open = "[".repeat(depth);
    let close = "]".repeat(depth);
    format!(
        "class A {{ x: number = (() => {{ const f = (): number => {{ throw 1; }}; \
         const g = {open}f{close}; return 5; }})(); }}\n\
         export function got(): number {{ try {{ return new A().x; }} catch {{ return 42; }} }}\n"
    )
}

const THROWS: &str = "const f = (): number => { throw 1; };";

fn throwing_class(body: &str) -> String {
    format!(
        "class A {{ x: number = (() => {{ {THROWS} {body} }})(); }}\n\
         export function got(): number {{ try {{ return new A().x; }} catch {{ return 42; }} }}\n"
    )
}

const THROW_CONTAINS: &str = "contains a closure that throws";
const UNTYPABLE_DECLARATION: &str = "declares a closure whose return type cannot be inferred";

#[test]
fn a_non_null_assertion_over_a_sequence_alias_is_refused() {
    assert_node_value_and_refusal(
        "nonnull_sequence_alias",
        &throwing_class("const g = (0, f); const h = g!; return h();"),
        42.0,
        THROW_CONTAINS,
    );
}

#[test]
fn a_non_null_assertion_over_a_nullable_alias_keeps_its_node_value() {
    let source = format!(
        "class A {{ x: number = (() => {{ {THROWS} const g: (() => number) | null = f; \
         return g!(); }})(); }}\n\
         export function got(): number {{ try {{ return new A().x; }} catch {{ return 42; }} }}\n"
    );
    assert_initializer_matches_node(
        "nonnull_nullable_alias",
        "fx_esc7_nonnull_nullable_alias",
        &source,
        42.0,
    );
}

#[test]
fn the_assertions_that_restore_the_static_type_keep_their_node_values() {
    for (label, package, body) in [
        (
            "asserted_sequence_alias",
            "fx_esc7_asserted_sequence_alias",
            "const g = (0, f); const h = g as () => number; return h();",
        ),
        (
            "nonnull_direct_alias",
            "fx_esc7_nonnull_direct_alias",
            "const g = f!; return g();",
        ),
    ] {
        assert_initializer_matches_node(label, package, &throwing_class(body), 42.0);
    }
}

#[test]
fn a_for_of_over_an_array_literal_holding_a_type_losing_alias_is_refused() {
    for (label, body, expected) in [
        (
            "for_of_calls_the_alias",
            "const g = (0, f); for (const h of [g]) { h(); } return 5;",
            42.0,
        ),
        (
            "for_of_returns_the_call",
            "const g = (0, f); for (const h of [g]) { return h(); }",
            42.0,
        ),
        (
            "for_in_over_the_alias",
            "const g = (0, f); for (const h in [g]) { const k = h; } return 5;",
            5.0,
        ),
    ] {
        assert_node_value_and_refusal(label, &throwing_class(body), expected, THROW_CONTAINS);
    }
}

#[test]
fn an_annotated_closure_inside_a_ternary_wrapper_is_refused() {
    let source = "function g(): number { return 5; }\n\
         class A { x: number = (() => { const c = 1; const f = c ? \
         ((): number => { try { return g(); } catch { return 4; } }) : \
         ((): number => { try { return g(); } catch { return 4; } }); return f(); })(); }\n\
         export function got(): number { try { return new A().x; } catch { return 42; } }\n";
    assert_node_value_and_refusal(
        "annotated_ternary_wrapper",
        source,
        5.0,
        UNTYPABLE_DECLARATION,
    );
}

#[test]
fn the_field_initializer_walk_finishes_for_deeply_nested_arrays() {
    for depth in [32_usize, 50] {
        let label = format!("arr_depth_{depth}");
        let source = nested_array_source(depth);
        let expected = node_number(&label, &source, "got()");
        assert_eq!(
            expected, 5.0,
            "{label}: node --experimental-strip-types must print 5"
        );
        let out = compile_bounded(&label, &source, Duration::from_secs(30));
        assert!(
            !out.has_errors(),
            "{label}: an array holding an uncalled throwing closure must stay typable; got {:?}",
            out.diagnostics
        );
        let rust = out.rust_source.expect("rust_source");
        run_generated(&label, &format!("fx_esc7_arr_depth_{depth}"), &rust, 5.0);
    }
}
