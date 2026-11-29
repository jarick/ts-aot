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
    let dir = std::env::temp_dir().join(format!("ts_aot_fx_esc2_{}_{label}", std::process::id()));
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

const ASYNC_FUNCTION_THROW: &str = r"
class A { x: number = (() => { async function f() { throw 1; } return 5; })(); }
export function got(): number { return new A().x; }
";

const GENERATOR_THROW: &str = r"
class A { x: number = (() => { function* g() { throw 1; } return 5; })(); }
export function got(): number { return new A().x; }
";

const GENERATOR_NO_THROW: &str = r"
class A { x: number = (() => { function* g() { yield 1; } return 5; })(); }
export function got(): number { return new A().x; }
";

const GENERATOR_CAUGHT_THROW: &str = r"
class A { x: number = (() => { function* g() { try { throw 1; } catch {} yield 1; } return 5; })(); }
export function got(): number { return new A().x; }
";

const GENERATOR_DECL_THROW_CAUGHT_BY_CLOSURE: &str = r"
class A { x: number = (() => { function* g() { const f = () => { throw 1; }; yield 1; } return 5; })(); }
export function got(): number { return new A().x; }
";

const GENERATOR_DEAD_BRANCH_THROW: &str = r"
class A { x: number = (() => { function* g() { if (false) { throw 1; } yield 1; } return 5; })(); }
export function got(): number { return new A().x; }
";

const SYNC_FUNCTION_THROW: &str = r"
class A { x: number = (() => { function inner() { throw 1; } return 5; })(); }
export function got(): number { return new A().x; }
";

const ASYNC_FUNCTION_ANNOTATED: &str = r"
class A { x: number = (() => { async function f(): number { return 1; } return 5; })(); }
export function got(): number { return new A().x; }
";

#[test]
fn a_throwing_async_function_inside_a_field_initializer_is_refused() {
    let printed = node_number("async_function_throw", ASYNC_FUNCTION_THROW, "got()");
    assert_eq!(
        printed, 5.0,
        "node --experimental-strip-types must print 5 for the async fixture"
    );
    assert_refusal(
        "async_function_throw",
        ASYNC_FUNCTION_THROW,
        "declares an async function whose return type cannot be inferred",
    );
}

#[test]
fn a_throwing_generator_inside_a_field_initializer_is_refused() {
    let printed = node_number("generator_throw", GENERATOR_THROW, "got()");
    assert_eq!(
        printed, 5.0,
        "node --experimental-strip-types must print 5 for the generator fixture"
    );
    assert_refusal(
        "generator_throw",
        GENERATOR_THROW,
        "declares a generator whose body throws",
    );
}

#[test]
fn a_generator_that_cannot_throw_keeps_its_field_initializer() {
    assert_initializer_matches_node(
        "generator_no_throw",
        "fx_esc2_generator_no_throw",
        GENERATOR_NO_THROW,
        5.0,
    );
    assert_initializer_matches_node(
        "generator_caught_throw",
        "fx_esc2_generator_caught_throw",
        GENERATOR_CAUGHT_THROW,
        5.0,
    );
    assert_initializer_matches_node(
        "generator_closure_throw",
        "fx_esc2_generator_closure_throw",
        GENERATOR_DECL_THROW_CAUGHT_BY_CLOSURE,
        5.0,
    );
}

#[test]
fn a_generator_whose_dead_branch_throws_is_refused() {
    assert_refusal(
        "generator_dead_branch",
        GENERATOR_DEAD_BRANCH_THROW,
        "declares a generator whose body throws",
    );
}

#[test]
fn a_sync_function_and_an_annotated_async_function_keep_their_initializer() {
    assert_initializer_matches_node(
        "sync_function_throw",
        "fx_esc2_sync_function_throw",
        SYNC_FUNCTION_THROW,
        5.0,
    );
    assert_initializer_matches_node(
        "async_function_annotated",
        "fx_esc2_async_annotated",
        ASYNC_FUNCTION_ANNOTATED,
        5.0,
    );
}

const THROW_AFTER_RETURN: &str = r"
class A { x: number = (() => { return 3; throw 1; })(); }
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

#[test]
fn a_throw_after_an_unconditional_transfer_does_not_stop_the_initializer() {
    assert_initializer_matches_node(
        "after_return",
        "fx_esc2_after_return",
        THROW_AFTER_RETURN,
        3.0,
    );
    assert_initializer_matches_node("after_break", "fx_esc2_after_break", THROW_AFTER_BREAK, 7.0);
    assert_initializer_matches_node(
        "after_continue",
        "fx_esc2_after_continue",
        THROW_AFTER_CONTINUE,
        9.0,
    );
}

#[test]
fn a_throw_that_reachability_makes_unreachable_does_not_stop_the_initializer() {
    assert_initializer_matches_node(
        "unreachable_catch",
        "fx_esc2_unreachable_catch",
        THROW_IN_UNREACHABLE_CATCH,
        3.0,
    );
    assert_initializer_matches_node(
        "unreachable_default",
        "fx_esc2_unreachable_default",
        THROW_IN_UNREACHABLE_DEFAULT,
        2.0,
    );
    assert_initializer_matches_node(
        "false_comparison",
        "fx_esc2_false_comparison",
        THROW_UNDER_FALSE_COMPARISON,
        3.0,
    );
}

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
fn the_handled_throws_keep_their_node_values() {
    assert_initializer_matches_node("try_catch", "fx_esc2_try_catch", TRY_CATCH_RETURNS, 2.0);
    assert_initializer_matches_node(
        "try_catch_binding",
        "fx_esc2_try_catch_binding",
        TRY_CATCH_BINDING_RETURNS,
        4.0,
    );
    assert_initializer_matches_node("dead_branch", "fx_esc2_dead_branch", DEAD_BRANCH_THROW, 3.0);
    assert_initializer_matches_node(
        "nested_never_called",
        "fx_esc2_nested_never_called",
        NESTED_FUNCTION_NEVER_CALLED,
        5.0,
    );
    assert_initializer_matches_node(
        "callee_in_try",
        "fx_esc2_callee_in_try",
        CALLEE_THROW_CAUGHT_BY_TRY,
        7.0,
    );
    assert_initializer_matches_node(
        "finally_returns",
        "fx_esc2_finally_returns",
        TRY_FINALLY_RETURNS,
        8.0,
    );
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
fn a_throw_that_reaches_the_initializer_is_still_refused() {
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
