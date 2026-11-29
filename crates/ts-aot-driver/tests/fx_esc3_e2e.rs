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
    let dir = std::env::temp_dir().join(format!("ts_aot_fx_esc3_{}_{label}", std::process::id()));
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

const WHILE_TRY_BREAK: &str = r"
class A { x: number = (() => { let i = 0; while (i < 3) { i = i + 1; try { break; } finally { } throw 1; } return 7; })(); }
export function got(): number { return new A().x; }
";

const WHILE_TRY_CONTINUE: &str = r"
class A { x: number = (() => { let i = 0; while (i < 3) { i = i + 1; try { continue; } finally { } throw 1; } return 9; })(); }
export function got(): number { return new A().x; }
";

const FOR_OF_TRY_BREAK: &str = r"
class A { x: number = (() => { const xs: number[] = [1, 2, 3]; let s = 0; for (const v of xs) { s = s + v; try { break; } finally { } throw 1; } return 7; })(); }
export function got(): number { return new A().x; }
";

#[test]
fn a_dead_throw_behind_a_try_finally_does_not_stop_the_initializer() {
    assert_initializer_matches_node(
        "while_try_break",
        "fx_esc3_while_try_break",
        WHILE_TRY_BREAK,
        7.0,
    );
    assert_initializer_matches_node(
        "while_try_continue",
        "fx_esc3_while_try_continue",
        WHILE_TRY_CONTINUE,
        9.0,
    );
    assert_initializer_matches_node(
        "for_of_try_break",
        "fx_esc3_for_of_try_break",
        FOR_OF_TRY_BREAK,
        7.0,
    );
}

const TRY_RETURN_DEAD_THROW: &str = r"
class A { x: number = (() => { try { return 3; throw 1; } catch { throw 2; } })(); }
export function got(): number { return new A().x; }
";

const TRY_DEAD_BRANCH_THEN_RETURN: &str = r"
class A { x: number = (() => { try { if (false) { throw 1; } return 3; } catch { throw 2; } })(); }
export function got(): number { return new A().x; }
";

const CONST_COMPARISON_FALSE: &str = r"
class A { x: number = (() => { const p = 1; const q = 2; if (p > q) { throw 1; } return 3; })(); }
export function got(): number { return new A().x; }
";

const CONST_ZERO_IS_FALSE: &str = r"
class A { x: number = (() => { const z = 0; if (z) { throw 1; } return 3; })(); }
export function got(): number { return new A().x; }
";

#[test]
fn a_dead_throw_behind_a_catch_or_a_constant_branch_does_not_stop_the_initializer() {
    assert_initializer_matches_node(
        "try_return_dead_throw",
        "fx_esc3_try_return_dead_throw",
        TRY_RETURN_DEAD_THROW,
        3.0,
    );
    assert_initializer_matches_node(
        "try_dead_branch_then_return",
        "fx_esc3_try_dead_branch_then_return",
        TRY_DEAD_BRANCH_THEN_RETURN,
        3.0,
    );
    assert_initializer_matches_node(
        "const_comparison_false",
        "fx_esc3_const_comparison_false",
        CONST_COMPARISON_FALSE,
        3.0,
    );
    assert_initializer_matches_node(
        "const_zero_is_false",
        "fx_esc3_const_zero_is_false",
        CONST_ZERO_IS_FALSE,
        3.0,
    );
}

const NESTED_TRY_DEAD_THROW: &str = r"
class A { x: number = (() => { try { try { return 3; throw 1; } catch { } } catch { throw 2; } })(); }
export function got(): number { return new A().x; }
";

#[test]
fn a_nested_try_whose_error_slots_cannot_be_typed_is_refused() {
    let printed = node_number("nested_try_dead_throw", NESTED_TRY_DEAD_THROW, "got()");
    assert_eq!(
        printed, 3.0,
        "node --experimental-strip-types must print 3 for the nested try fixture"
    );
    assert_refusal(
        "nested_try_dead_throw",
        NESTED_TRY_DEAD_THROW,
        "calls a closure whose return type cannot be inferred",
    );
}

const OPTIONAL_CLOSURE_CALL_THROWS: &str = r"
class A { x: number = (() => { let f: (() => number) | null = (): number => { throw 1; }; return f?.(); })(); }
export function got(): number { try { return new A().x; } catch { return 42; } }
";

#[test]
fn an_optional_call_through_a_nullable_throwing_closure_stays_refused() {
    assert_refusal(
        "optional_call",
        OPTIONAL_CLOSURE_CALL_THROWS,
        "contains a closure that throws",
    );
}

const THROW_AFTER_RETURN: &str = r"
class A { x: number = (() => { return 3; throw 1; })(); }
export function got(): number { return new A().x; }
";

const THROW_IN_UNREACHABLE_CATCH: &str = r"
class A { x: number = (() => { try { return 3; } catch { throw 1; } })(); }
export function got(): number { return new A().x; }
";

const THROW_IN_UNREACHABLE_DEFAULT: &str = r"
class A { x: number = (() => { switch (0) { case 0: return 2; default: throw 1; } })(); }
export function got(): number { return new A().x; }
";

const THROW_UNDER_FALSE_COMPARISON: &str = r"
class A { x: number = (() => { if (1 > 2) { throw 1; } return 3; })(); }
export function got(): number { return new A().x; }
";

const THROW_AFTER_BREAK: &str = r"
class A { x: number = (() => { let i = 0; while (i < 3) { i = i + 1; break; throw 1; } return 7; })(); }
export function got(): number { return new A().x; }
";

const THROW_AFTER_CONTINUE: &str = r"
class A { x: number = (() => { let i = 0; while (i < 3) { i = i + 1; continue; throw 1; } return 9; })(); }
export function got(): number { return new A().x; }
";

const TRY_CATCH_RETURNS: &str = r"
class A { x: number = (() => { try { throw 1; } catch { return 2; } })(); }
export function got(): number { return new A().x; }
";

const TRY_CATCH_BINDING_RETURNS: &str = r"
class A { x: number = (() => { try { throw 1; } catch (e) { return 4; } })(); }
export function got(): number { return new A().x; }
";

const DEAD_BRANCH_THROW: &str = r"
class A { x: number = (() => { if (false) { throw 1; } return 3; })(); }
export function got(): number { return new A().x; }
";

const NESTED_FUNCTION_NEVER_CALLED: &str = r"
class A { x: number = (() => { function inner() { throw 1; } return 5; })(); }
export function got(): number { return new A().x; }
";

const CALLEE_THROW_CAUGHT_BY_TRY: &str = r"
class A {
  x: number = ((): number => {
    function h(): number { throw 1; }
    try { h(); } catch { return 7; }
  })();
}
export function got(): number { return new A().x; }
";

const TRY_FINALLY_RETURNS: &str = r"
class A { x: number = (() => { try { throw 1; } finally { return 8; } })(); }
export function got(): number { return new A().x; }
";

#[test]
fn the_reachability_shapes_that_already_worked_keep_their_node_values() {
    for (label, package, source, expected) in [
        (
            "after_return",
            "fx_esc3_after_return",
            THROW_AFTER_RETURN,
            3.0,
        ),
        (
            "unreachable_catch",
            "fx_esc3_unreachable_catch",
            THROW_IN_UNREACHABLE_CATCH,
            3.0,
        ),
        (
            "unreachable_default",
            "fx_esc3_unreachable_default",
            THROW_IN_UNREACHABLE_DEFAULT,
            2.0,
        ),
        (
            "false_comparison",
            "fx_esc3_false_comparison",
            THROW_UNDER_FALSE_COMPARISON,
            3.0,
        ),
        ("after_break", "fx_esc3_after_break", THROW_AFTER_BREAK, 7.0),
        (
            "after_continue",
            "fx_esc3_after_continue",
            THROW_AFTER_CONTINUE,
            9.0,
        ),
        ("try_catch", "fx_esc3_try_catch", TRY_CATCH_RETURNS, 2.0),
        (
            "try_catch_binding",
            "fx_esc3_try_catch_binding",
            TRY_CATCH_BINDING_RETURNS,
            4.0,
        ),
        ("dead_branch", "fx_esc3_dead_branch", DEAD_BRANCH_THROW, 3.0),
        (
            "nested_never_called",
            "fx_esc3_nested_never_called",
            NESTED_FUNCTION_NEVER_CALLED,
            5.0,
        ),
        (
            "callee_in_try",
            "fx_esc3_callee_in_try",
            CALLEE_THROW_CAUGHT_BY_TRY,
            7.0,
        ),
        (
            "finally_returns",
            "fx_esc3_finally_returns",
            TRY_FINALLY_RETURNS,
            8.0,
        ),
    ] {
        assert_initializer_matches_node(label, package, source, expected);
    }
}

const INVOKED_CLOSURE_THROW: &str = r"
class A { x: number = (() => { throw 1; })(); }
export function got(): number { try { const a = new A(); return a.x; } catch { return 42; } }
";

const STORED_THROWING_CLOSURE: &str = r"
class A { f: () => number = (): number => { throw 1; }; }
export function got(): number { const a = new A(); try { return a.f(); } catch { return 42; } }
";

const INVOKED_NESTED_THROW: &str = r"
class A { x: number = (() => { const h = (): number => { throw 1; }; return h(); })(); }
export function got(): number { try { const a = new A(); return a.x; } catch { return 42; } }
";

const THROWING_ARROW_PASSED_IN: &str = r"
function take(f: () => number): number { return f(); }
class A { x: number = take((): number => { throw 1; }); }
export function got(): number { try { const a = new A(); return a.x; } catch { return 42; } }
";

const LOCAL_CLASS_THROW: &str = r"
export function got(): number {
  class L { x: number = (() => { throw 1; })(); }
  try { const l = new L(); return l.x; } catch { return 42; }
}
";

const CATCH_RETHROWS: &str = r"
class A { x: number = (() => { try { throw 1; } catch { throw 2; } })(); }
export function got(): number { try { return new A().x; } catch { return 42; } }
";

const NON_CONSTANT_CASE_THROWS: &str = r"
class A { x: number = (() => { const y = 0; switch (0) { case y: throw 1; default: return 2; } })(); }
export function got(): number { try { return new A().x; } catch { return 42; } }
";

const RETURNING_CALL_THROWS_AND_RETHROWS: &str = r"
class A {
  x: number = (() => {
    const f = (): number => { throw 1; };
    try { return f(); } catch { throw 2; }
  })();
}
export function got(): number { try { return new A().x; } catch { return 42; } }
";

#[test]
fn the_conservative_refusals_stay_refused() {
    for (label, source) in [
        ("invoked_closure", INVOKED_CLOSURE_THROW),
        ("stored_closure", STORED_THROWING_CLOSURE),
        ("invoked_nested", INVOKED_NESTED_THROW),
        ("arrow_argument", THROWING_ARROW_PASSED_IN),
        ("local_class", LOCAL_CLASS_THROW),
        ("catch_rethrows", CATCH_RETHROWS),
        ("non_constant_case", NON_CONSTANT_CASE_THROWS),
        (
            "returning_call_rethrows",
            RETURNING_CALL_THROWS_AND_RETHROWS,
        ),
    ] {
        assert_refusal(label, source, "throws");
    }
}
