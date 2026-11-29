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
    let dir = std::env::temp_dir().join(format!("ts_aot_fx_e416_{}_{label}", std::process::id()));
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

fn assert_refusal(source: &str, code: &str, message: &str) {
    let out = compile(source);
    let diagnostic = out
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code.as_str() == code)
        .unwrap_or_else(|| panic!("expected a {code} diagnostic; got {:?}", out.diagnostics));
    assert!(
        diagnostic.message.contains(message),
        "the {code} must say {message:?}; got: {}",
        diagnostic.message
    );
    assert!(
        out.rust_source.is_none(),
        "a refused source must not emit rust; got:\n{}",
        out.rust_source.unwrap_or_default()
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
fn a_throw_handled_by_its_own_catch_does_not_stop_the_initializer() {
    assert_initializer_matches_node("try_catch", "fx_e416_try_catch", TRY_CATCH_RETURNS, 2.0);
}

#[test]
fn a_throw_handled_by_a_catch_binding_does_not_stop_the_initializer() {
    assert_initializer_matches_node(
        "try_catch_binding",
        "fx_e416_try_catch_binding",
        TRY_CATCH_BINDING_RETURNS,
        4.0,
    );
}

#[test]
fn a_throw_in_a_statically_dead_branch_does_not_stop_the_initializer() {
    assert_initializer_matches_node("dead_branch", "fx_e416_dead_branch", DEAD_BRANCH_THROW, 3.0);
}

#[test]
fn a_throwing_nested_function_that_is_never_called_does_not_stop_the_initializer() {
    assert_initializer_matches_node(
        "nested_never_called",
        "fx_e416_nested_never_called",
        NESTED_FUNCTION_NEVER_CALLED,
        5.0,
    );
}

#[test]
fn a_throwing_callee_inside_a_try_does_not_stop_the_initializer() {
    assert_initializer_matches_node(
        "callee_in_try",
        "fx_e416_callee_in_try",
        CALLEE_THROW_CAUGHT_BY_TRY,
        7.0,
    );
}

#[test]
fn a_throw_overridden_by_finally_does_not_stop_the_initializer() {
    assert_initializer_matches_node(
        "finally_returns",
        "fx_e416_finally_returns",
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

const NESTED_THROW_INVOKED_OUTSIDE_TRY: &str = r"
class A { x: number = (() => { const k = () => { throw 1; }; return k(); })(); }
export function got(): number { try { return new A().x; } catch { return 42; } }
";

#[test]
fn a_throw_that_reaches_the_initializer_is_still_refused() {
    for source in [
        INVOKED_CLOSURE_THROW,
        STORED_THROWING_CLOSURE,
        INVOKED_NESTED_THROW,
        THROWING_ARROW_PASSED_IN,
        LOCAL_CLASS_THROW,
        CATCH_RETHROWS,
        NESTED_THROW_INVOKED_OUTSIDE_TRY,
    ] {
        assert_refusal(source, "E0416", "contains a closure that throws");
    }
}

const FIELD_INIT_ARITHMETIC: &str = r"
class A { x: number = 1 + 2; }
export function got(): number { return new A().x; }
";

const FIELD_INIT_CALL: &str = r"
function g(): number { return 3; }
class A { x: number = g(); }
export function got(): number { return new A().x; }
";

const FIELD_INIT_CLOSURE: &str = r"
class A { f: () => number = (): number => 5.0; }
export function got(): number { return new A().f(); }
";

const FIELD_INIT_EMPTY_ARRAY: &str = r"
class A { xs: number[] = []; }
export function got(): number { return new A().xs.length; }
";

const FIELD_INIT_DECLARATION_ORDER: &str = r"
const log: number[] = [];
function mark(v: number): number { log.push(v); return v; }
class A { a: number = mark(1); b: number = mark(2); }
export function got(): number { new A(); return log[0] * 10 + log[1]; }
";

#[test]
fn the_already_working_initializers_still_lower() {
    assert_initializer_matches_node(
        "arithmetic",
        "fx_e416_arithmetic",
        FIELD_INIT_ARITHMETIC,
        3.0,
    );
    assert_initializer_matches_node("call", "fx_e416_call", FIELD_INIT_CALL, 3.0);
    assert_initializer_matches_node("closure", "fx_e416_closure", FIELD_INIT_CLOSURE, 5.0);
    assert_initializer_matches_node(
        "empty_array",
        "fx_e416_empty_array",
        FIELD_INIT_EMPTY_ARRAY,
        0.0,
    );
    assert_initializer_matches_node(
        "declaration_order",
        "fx_e416_declaration_order",
        FIELD_INIT_DECLARATION_ORDER,
        12.0,
    );
}

const FIELD_INIT_READS_THIS: &str = r"
class A { a: number = 1; b: number = this.a + 1; }
export function got(): number { return new A().b; }
";

#[test]
fn an_initializer_that_reads_the_instance_is_still_refused() {
    assert_refusal(
        FIELD_INIT_READS_THIS,
        "E0419",
        "reads the instance it is stored in",
    );
}
