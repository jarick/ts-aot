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
    let dir = std::env::temp_dir().join(format!("ts_aot_fx_esc5_{}_{label}", std::process::id()));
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

fn assert_node_value_and_refusal(label: &str, source: &str, expected: f64, message: &str) {
    let printed = node_number(label, source, "got()");
    assert_eq!(
        printed, expected,
        "{label}: node --experimental-strip-types must print {expected}"
    );
    assert_refusal(label, source, message);
}

const SEQUENCE_ALIAS_THROWS: &str = r"
class A { x: number = (() => { const f = (): number => { throw 1; }; const g = (0, f); return g(); })(); }
export function got(): number { try { return new A().x; } catch { return 42; } }
";

const DOUBLE_SEQUENCE_ALIAS_THROWS: &str = r"
class A { x: number = (() => { const f = (): number => { throw 1; }; const g = (0, f); const h = (0, g); return h(); })(); }
export function got(): number { try { return new A().x; } catch { return 42; } }
";

const TERNARY_ALIAS_THROWS: &str = r"
class A { x: number = (() => { const f = (): number => { throw 1; }; const g = true ? f : f; return g(); })(); }
export function got(): number { try { return new A().x; } catch { return 42; } }
";

const ALIAS_CHAIN_THROUGH_SEQUENCE_THROWS: &str = r"
class A { x: number = (() => { const f = (): number => { throw 1; }; const g = f; const h = (0, g); return h(); })(); }
export function got(): number { try { return new A().x; } catch { return 42; } }
";

#[test]
fn a_throwing_closure_reached_through_a_sequence_alias_is_refused() {
    assert_node_value_and_refusal(
        "sequence_alias",
        SEQUENCE_ALIAS_THROWS,
        42.0,
        "contains a closure that throws",
    );
}

#[test]
fn a_throwing_closure_reached_through_a_double_sequence_alias_is_refused() {
    assert_node_value_and_refusal(
        "double_sequence_alias",
        DOUBLE_SEQUENCE_ALIAS_THROWS,
        42.0,
        "contains a closure that throws",
    );
}

#[test]
fn a_throwing_closure_reached_through_a_ternary_alias_is_refused() {
    assert_node_value_and_refusal(
        "ternary_alias",
        TERNARY_ALIAS_THROWS,
        42.0,
        "contains a closure that throws",
    );
}

#[test]
fn a_throwing_closure_reached_through_an_alias_chain_inside_a_sequence_is_refused() {
    assert_node_value_and_refusal(
        "alias_chain_inside_sequence",
        ALIAS_CHAIN_THROUGH_SEQUENCE_THROWS,
        42.0,
        "contains a closure that throws",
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

const OPTIONAL_CLOSURE_CALL_THROWS: &str = r"
class A { x: number = (() => { let f: (() => number) | null = (): number => { throw 1; }; return f?.(); })(); }
export function got(): number { try { return new A().x; } catch { return 42; } }
";

#[test]
fn the_throwing_closure_acceptances_that_now_work_keep_their_node_values() {
    for (label, package, source) in [
        (
            "closure_alias",
            "fx_esc5_closure_alias",
            CLOSURE_ALIAS_THROWS,
        ),
        (
            "closure_argument",
            "fx_esc5_closure_argument",
            CLOSURE_ARGUMENT_THROWS,
        ),
        (
            "returned_closure",
            "fx_esc5_returned_closure",
            RETURNED_CLOSURE_CALL_THROWS,
        ),
    ] {
        assert_initializer_matches_node(label, package, source, 42.0);
    }
}

#[test]
fn an_optional_call_through_a_nullable_throwing_closure_stays_refused() {
    assert_node_value_and_refusal(
        "optional_call",
        OPTIONAL_CLOSURE_CALL_THROWS,
        42.0,
        "contains a closure that throws",
    );
}

const DECLARED_CLOSURE_PASSED_TO_A_CALLER: &str = r"
function g(): number { return 5; }
function take(f: () => number): number { return f(); }
class A { x: number = (() => { const f = () => { try { return g(); } catch { return 4; } }; return take(f); })(); }
export function got(): number { try { return new A().x; } catch { return 42; } }
";

const DECLARED_CLOSURE_IGNORED_BY_A_CALLER: &str = r"
function g(): number { return 5; }
function ignore(f: () => number): number { return 5; }
class A { x: number = (() => { const f = () => { try { return g(); } catch { return 4; } }; return ignore(f); })(); }
export function got(): number { try { return new A().x; } catch { return 42; } }
";

const DECLARED_CLOSURE_NEVER_USED: &str = r"
function g(): number { return 5; }
class A { x: number = (() => { const f = () => { try { return g(); } catch { return 4; } }; const h = (): number => 5; return h(); })(); }
export function got(): number { try { return new A().x; } catch { return 42; } }
";

const DECLARED_CLOSURE_BEHIND_A_LITERAL_RETURN: &str = r"
function g(): number { return 5; }
class A { x: number = (() => { const f = () => { try { return g(); } catch { return 4; } }; return 6; })(); }
export function got(): number { try { return new A().x; } catch { return 42; } }
";

#[test]
fn a_declared_closure_with_an_untyped_return_and_a_try_is_refused_when_it_is_passed() {
    assert_node_value_and_refusal(
        "declared_passed",
        DECLARED_CLOSURE_PASSED_TO_A_CALLER,
        5.0,
        "declares a closure whose return type cannot be inferred",
    );
}

#[test]
fn a_declared_closure_with_an_untyped_return_and_a_try_is_refused_when_a_caller_ignores_it() {
    assert_node_value_and_refusal(
        "declared_ignored",
        DECLARED_CLOSURE_IGNORED_BY_A_CALLER,
        5.0,
        "declares a closure whose return type cannot be inferred",
    );
}

#[test]
fn a_declared_closure_with_an_untyped_return_and_a_try_is_refused_when_nothing_uses_it() {
    assert_node_value_and_refusal(
        "declared_unused",
        DECLARED_CLOSURE_NEVER_USED,
        5.0,
        "declares a closure whose return type cannot be inferred",
    );
}

#[test]
fn a_declared_closure_behind_a_literal_return_is_refused() {
    assert_node_value_and_refusal(
        "declared_behind_literal",
        DECLARED_CLOSURE_BEHIND_A_LITERAL_RETURN,
        6.0,
        "declares a closure whose return type cannot be inferred",
    );
}

const INFERRED_LITERAL_TRY: &str = r"
class A { x: number = (() => { const f = () => { try { return 5; } catch { return 4; } }; return f(); })(); }
export function got(): number { try { return new A().x; } catch { return 42; } }
";

const CATCH_RETURNS_A_VALUE: &str = r"
class A { x: number = (() => { const f = () => { try { throw 1; } catch { return 4; } }; return f(); })(); }
export function got(): number { try { return new A().x; } catch { return 42; } }
";

const TRY_WITH_A_FINALLY: &str = r"
class A { x: number = (() => { const f = () => { try { return 5; } catch { return 4; } finally { } }; return f(); })(); }
export function got(): number { try { return new A().x; } catch { return 42; } }
";

const ANNOTATED_CLOSURE_WITH_A_TRY: &str = r"
function g(): number { return 5; }
class A { x: number = (() => { const f = (): number => { try { return g(); } catch { return 4; } }; return f(); })(); }
export function got(): number { try { return new A().x; } catch { return 42; } }
";

#[test]
fn the_closure_declarations_that_stay_typable_keep_their_node_values() {
    for (label, package, source, expected) in [
        (
            "inferred_literal",
            "fx_esc5_inferred_literal",
            INFERRED_LITERAL_TRY,
            5.0,
        ),
        (
            "catch_returns",
            "fx_esc5_catch_returns",
            CATCH_RETURNS_A_VALUE,
            4.0,
        ),
        (
            "try_finally",
            "fx_esc5_try_finally",
            TRY_WITH_A_FINALLY,
            5.0,
        ),
        (
            "annotated",
            "fx_esc5_annotated",
            ANNOTATED_CLOSURE_WITH_A_TRY,
            5.0,
        ),
    ] {
        assert_initializer_matches_node(label, package, source, expected);
    }
}
