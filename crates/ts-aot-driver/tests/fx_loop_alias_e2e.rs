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
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_fx_loop_alias_{}_{label}",
        std::process::id()
    ));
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

fn assert_generated_matches_node(label: &str, package: &str, source: &str, call: &str) {
    let expected = node_number(label, source, call);
    let out = compile(source);
    assert!(
        !out.has_errors(),
        "{label} must compile; got {:?}",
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

const TWO_FOR_EVER_LOOPS_ACROSS_A_CONSTRUCTION: &str = r"
function f(): number {
  const items: number[] = [1, 2];
  for (;;) { items[0] = 5; break; }
  class C { read(): number { return items[0]; } }
  for (;;) { const c = new C(); break; }
  return items[0];
}
export function got(): number { return f(); }
";

const A_WHILE_LOOP_BEFORE_A_FOR_EVER_LOOP: &str = r"
function f(): number {
  const items: number[] = [1, 2];
  while (true) { items[0] = 5; break; }
  class C { read(): number { return items[0]; } }
  for (;;) { const c = new C(); break; }
  return items[0];
}
export function got(): number { return f(); }
";

const A_MUTATION_IN_THE_CONSTRUCTING_FOR_EVER_LOOP: &str = r"
function f(): number {
  const items: number[] = [1, 2];
  class C { read(): number { return items[0]; } }
  for (;;) { const c = new C(); items[0] = 7; break; }
  return items[0];
}
export function got(): number { return f(); }
";

#[test]
fn two_for_ever_loops_around_a_construction_compile() {
    assert_generated_matches_node(
        "two_for_loops",
        "fx_loop_alias_two_for_loops",
        TWO_FOR_EVER_LOOPS_ACROSS_A_CONSTRUCTION,
        "got()",
    );
}

#[test]
fn a_while_loop_before_a_for_ever_loop_still_compiles() {
    assert_generated_matches_node(
        "while_then_for",
        "fx_loop_alias_while_then_for",
        A_WHILE_LOOP_BEFORE_A_FOR_EVER_LOOP,
        "got()",
    );
}

#[test]
fn a_mutation_inside_the_constructing_loop_is_still_refused() {
    assert_refusal(
        A_MUTATION_IN_THE_CONSTRUCTING_FOR_EVER_LOOP,
        "E0419",
        "modified in the enclosing function after the class is constructed",
    );
}

const FIELD_INIT_THROWING_CLOSURE_CALL: &str = r"
class A { x: number = (() => { throw 1; })(); }
export function got(): number { try { const a = new A(); return a.x; } catch { return 42; } }
";

const FIELD_INIT_THROWING_CLOSURE_VALUE: &str = r"
class A { f: () => number = (): number => { throw 1; }; }
export function got(): number { const a = new A(); try { return a.f(); } catch { return 42; } }
";

const LOCAL_FIELD_INIT_THROWING_CLOSURE: &str = r"
export function got(): number {
  class L { x: number = (() => { throw 1; })(); }
  try { const l = new L(); return l.x; } catch { return 42; }
}
";

const FIELD_INIT_NESTED_THROWING_CLOSURE: &str = r"
class A { x: number = ((): number => { const h = () => { throw 1; }; return 1; })(); }
export function got(): number { return new A().x; }
";

const FIELD_INIT_THROWING_CALL: &str = r"
function boom(): number { throw 1; }
class A { x: number = boom(); }
export function got(): number { new A(); return 1; }
";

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

const FIELD_INIT_READS_THIS: &str = r"
class A { a: number = 1; b: number = this.a + 1; }
export function got(): number { return new A().b; }
";

#[test]
fn a_throwing_closure_in_a_field_initializer_is_refused() {
    for source in [
        FIELD_INIT_THROWING_CLOSURE_CALL,
        FIELD_INIT_THROWING_CLOSURE_VALUE,
        LOCAL_FIELD_INIT_THROWING_CLOSURE,
    ] {
        assert_refusal(source, "E0416", "contains a closure that throws");
    }
}

#[test]
fn a_never_called_throwing_closure_in_a_field_initializer_matches_node() {
    assert_generated_matches_node(
        "field_nested_throwing_closure",
        "fx_loop_alias_field_nested_throwing_closure",
        FIELD_INIT_NESTED_THROWING_CLOSURE,
        "got()",
    );
}

#[test]
fn a_direct_throwing_call_in_a_field_initializer_is_still_refused() {
    assert_refusal(
        FIELD_INIT_THROWING_CALL,
        "E0416",
        "propagates no error type",
    );
}

#[test]
fn the_supported_field_initializers_still_lower() {
    assert_generated_matches_node(
        "field_arithmetic",
        "fx_loop_alias_field_arithmetic",
        FIELD_INIT_ARITHMETIC,
        "got()",
    );
    assert_generated_matches_node(
        "field_call",
        "fx_loop_alias_field_call",
        FIELD_INIT_CALL,
        "got()",
    );
    assert_generated_matches_node(
        "field_closure",
        "fx_loop_alias_field_closure",
        FIELD_INIT_CLOSURE,
        "got()",
    );
    assert_generated_matches_node(
        "field_empty_array",
        "fx_loop_alias_field_empty_array",
        FIELD_INIT_EMPTY_ARRAY,
        "got()",
    );
    assert_generated_matches_node(
        "field_declaration_order",
        "fx_loop_alias_field_order",
        FIELD_INIT_DECLARATION_ORDER,
        "got()",
    );
}

#[test]
fn a_field_initializer_reading_the_instance_is_still_refused() {
    assert_refusal(
        FIELD_INIT_READS_THIS,
        "E0419",
        "reads the instance it is stored in",
    );
}

const ALIAS_COPIED_BEFORE_ITS_SOURCE_IS_REBOUND: &str = r"
function f(): number {
  const items: number[] = [1, 2]; const other: number[] = [9, 9];
  let a: number[] = items;
  let b: number[] = a;
  a = other;
  class C { read(): number { return b[0]; } }
  const c = new C();
  a[0] = 7;
  return c.read();
}
export function got(): number { return f(); }
";

const ALIAS_MUTATION_AFTER_THE_CONSTRUCTION: &str = r"
function f(): number {
  const items: number[] = [1, 2];
  let alias: number[] = items;
  class C { read(): number { return items[0]; } }
  const c = new C();
  alias[0] = 7;
  return c.read();
}
export function got(): number { return f(); }
";

const ALIAS_MUTATION_WITHOUT_A_CONSTRUCTION: &str = r"
function f(): number {
  const items: number[] = [1, 2];
  let alias: number[] = items;
  alias[0] = 7;
  class C { read(): number { return items[0]; } }
  return items[0];
}
export function got(): number { return f(); }
";

const CYCLIC_ALIASES_STILL_NAME_THE_CAPTURED_ARRAY: &str = r"
function f(): number {
  const items: number[] = [1, 2];
  let a: number[] = items;
  let b: number[] = a;
  b = a;
  a = b;
  class C { read(): number { return items[0]; } }
  const c = new C();
  a[0] = 7;
  return c.read();
}
export function got(): number { return f(); }
";

#[test]
fn an_alias_copied_before_its_source_is_rebound_compiles() {
    assert_generated_matches_node(
        "alias_copy",
        "fx_loop_alias_alias_copy",
        ALIAS_COPIED_BEFORE_ITS_SOURCE_IS_REBOUND,
        "got()",
    );
}

#[test]
fn an_alias_that_still_names_the_captured_array_is_still_refused() {
    for source in [
        ALIAS_MUTATION_AFTER_THE_CONSTRUCTION,
        ALIAS_MUTATION_WITHOUT_A_CONSTRUCTION,
        CYCLIC_ALIASES_STILL_NAME_THE_CAPTURED_ARRAY,
    ] {
        assert_refusal(
            source,
            "E0419",
            "modified in the enclosing function after the class is constructed",
        );
    }
}
