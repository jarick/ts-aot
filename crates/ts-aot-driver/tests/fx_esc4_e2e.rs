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
    let dir = std::env::temp_dir().join(format!("ts_aot_fx_esc4_{}_{label}", std::process::id()));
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
    let main = format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\n\
         struct NoHost;\nimpl Host for NoHost {{}}\n\n\
         fn main() {{\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    \
         assert_eq!({package}::got(&ctx), {expected:?}_f64, \"{label} must produce the value node \
         --experimental-strip-types produces\");\n    println!(\"ok\");\n}}\n"
    );
    let stdout = run_generated_crate(package, &rust, &main);
    assert!(stdout.contains("ok"), "got stdout:\n{stdout}");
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

const CLOSURE_ALIAS_THROWS: &str = r"
class A { x: number = (() => { const f = (): number => { throw 1; }; const g = f; return g(); })(); }
export function got(): number { try { return new A().x; } catch { return 42; } }
";

const CLOSURE_ARGUMENT_THROWS: &str = r"
function take(f: () => number): number { return f(); }
class A { x: number = (() => { const f = (): number => { throw 1; }; return take(f); })(); }
export function got(): number { try { return new A().x; } catch { return 42; } }
";

const RETURNED_CLOSURE_CALL_THROWS: &str = r"
class A { x: number = (() => { function mk(): () => number { return (): number => { throw 1; }; } const f = mk(); return f(); })(); }
export function got(): number { try { return new A().x; } catch { return 42; } }
";

#[test]
fn a_throwing_closure_reached_through_an_alias_runs_to_the_node_value() {
    assert_initializer_matches_node(
        "closure_alias",
        "fx_esc4_closure_alias",
        CLOSURE_ALIAS_THROWS,
        42.0,
    );
}

#[test]
fn a_throwing_closure_passed_to_a_function_that_calls_it_runs_to_the_node_value() {
    assert_initializer_matches_node(
        "closure_argument",
        "fx_esc4_closure_argument",
        CLOSURE_ARGUMENT_THROWS,
        42.0,
    );
}

#[test]
fn a_throwing_closure_returned_by_a_call_runs_to_the_node_value() {
    assert_initializer_matches_node(
        "returned_closure",
        "fx_esc4_returned_closure",
        RETURNED_CLOSURE_CALL_THROWS,
        42.0,
    );
}

const OPTIONAL_CLOSURE_CALL_THROWS: &str = r"
class A { x: number = (() => { let f: (() => number) | null = (): number => { throw 1; }; return f?.(); })(); }
export function got(): number { try { return new A().x; } catch { return 42; } }
";

#[test]
fn an_optional_call_through_a_nullable_throwing_closure_stays_refused() {
    let printed = node_number("optional_call", OPTIONAL_CLOSURE_CALL_THROWS, "got()");
    assert_eq!(
        printed, 42.0,
        "node --experimental-strip-types must print 42 for the optional call fixture"
    );
    assert_refusal(
        "optional_call",
        OPTIONAL_CLOSURE_CALL_THROWS,
        "contains a closure that throws",
    );
}

const LOCAL_UNINFERRED_TRY: &str = r"
function g(): number { return 5; }
class A { x: number = (() => { const f = () => { try { return g(); } catch { return 4; } }; return f(); })(); }
export function got(): number { return new A().x; }
";

#[test]
fn a_local_closure_with_an_untyped_return_and_a_try_is_refused() {
    let printed = node_number("local_uninferred_try", LOCAL_UNINFERRED_TRY, "got()");
    assert_eq!(
        printed, 5.0,
        "node --experimental-strip-types must print 5 for the untyped local closure fixture"
    );
    assert_refusal(
        "local_uninferred_try",
        LOCAL_UNINFERRED_TRY,
        "calls a closure whose return type cannot be inferred",
    );
}

const IIFE_UNINFERRED_TRY: &str = r"
function g(): number { return 5; }
class A { x: number = (() => { try { return g(); } catch { return 4; } })(); }
export function got(): number { return new A().x; }
";

#[test]
fn an_iife_closure_with_an_untyped_return_and_a_try_stays_refused() {
    let printed = node_number("iife_uninferred_try", IIFE_UNINFERRED_TRY, "got()");
    assert_eq!(
        printed, 5.0,
        "node --experimental-strip-types must print 5 for the untyped iife fixture"
    );
    assert_refusal(
        "iife_uninferred_try",
        IIFE_UNINFERRED_TRY,
        "calls a closure whose return type cannot be inferred",
    );
}

const ANNOTATED_LOCAL_TRY: &str = r"
function g(): number { return 5; }
class A { x: number = (() => { const f = (): number => { try { return g(); } catch { return 4; } }; return f(); })(); }
export function got(): number { return new A().x; }
";

#[test]
fn an_annotated_local_closure_with_a_try_keeps_its_node_value() {
    assert_initializer_matches_node(
        "annotated_local_try",
        "fx_esc4_annotated_local_try",
        ANNOTATED_LOCAL_TRY,
        5.0,
    );
}
