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

fn node_output(label: &str, source: &str, expression: &str) -> std::process::Output {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_rv2_decl_{}_{}_{}",
        std::process::id(),
        label,
        counter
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
    output
}

fn node_number(label: &str, source: &str, expression: &str) -> f64 {
    let output = node_output(label, source, expression);
    assert!(
        output.status.success(),
        "{label}: node --experimental-strip-types must run the fixture;\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout)
        .trim()
        .parse::<f64>()
        .unwrap_or_else(|_| panic!("{label}: node must print a number for `{expression}`"))
}

fn diagnostic_message(out: &DriverOutput, label: &str, code: &str) -> String {
    let Some(diagnostic) = out
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code.as_str() == code)
    else {
        panic!(
            "{label}: expected a {code} diagnostic; got {:?}",
            out.diagnostics
        );
    };
    diagnostic.message.clone()
}

fn assert_refusal(label: &str, source: &str, code: &str, message: &str) {
    let out = compile(source);
    let found = diagnostic_message(&out, label, code);
    assert!(
        found.contains(message),
        "{label}: the {code} must say {message:?}; got: {found}"
    );
    assert!(
        out.rust_source.is_none(),
        "{label}: a refused source must not emit rust; got:\n{}",
        out.rust_source.unwrap_or_default()
    );
}

fn main_for(package: &str) -> String {
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\nstruct NoHost;\nimpl Host for NoHost {{}}\n\n\
         fn main() {{\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    \
         let value = {package}::got(&ctx);\n    println!(\"value={{value}}\");\n}}\n"
    )
}

fn assert_generated_matches_node(label: &str, package: &str, source: &str, expected: f64) {
    let printed = node_number(label, source, "got()");
    assert_eq!(
        printed, expected,
        "{label}: node --experimental-strip-types must print {expected}"
    );
    let out = compile(source);
    assert!(
        !out.has_errors(),
        "{label}: node returns {expected} here, but the AOT compiler refuses the source: {:?}",
        out.diagnostics
    );
    let rust = out.rust_source.expect("rust_source");
    let output = run_generated_crate_output(package, &rust, &main_for(package));
    assert!(
        output.status.success(),
        "{label}: the generated crate must build and run;\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let value: f64 = stdout
        .lines()
        .find_map(|line| line.strip_prefix("value="))
        .and_then(|value| value.trim().parse().ok())
        .unwrap_or_else(|| {
            panic!("{label}: the generated crate must print a value; got:\n{stdout}")
        });
    assert_eq!(
        value, expected,
        "{label}: the generated crate must print node's value"
    );
}

const FINALLY_ESCAPING_ALIAS: &str = r"
function f(go: boolean): number {
  const items: number[] = [1, 2];
  const other: number[] = [9, 9];
  let alias: number[] = other;
  class C { read(): number { return items[0]; } }
  const c = new C();
  try {
    try {
      if (go) { throw 2; }
    } catch {
      if (go) { alias = items; throw 1; }
      alias = other;
    } finally {
      alias[0] = 7;
    }
  } catch {
  }
  return c.read() * 1000 + items[0] * 100 + alias[0];
}
export function got(): number { return f(true); }
";

#[test]
fn a_finally_block_joins_the_escaping_catch_alias_state() {
    assert_eq!(
        node_number("finally_escaping_alias", FINALLY_ESCAPING_ALIAS, "got()"),
        7707.0,
        "node reads the array the catch bound through the escaping throw, so the finally mutation \
         is visible to the class method"
    );
    assert_refusal(
        "finally_escaping_alias",
        FINALLY_ESCAPING_ALIAS,
        "E0419",
        "modified in the enclosing function after the class is constructed",
    );
}

const FINALLY_FORMS: &[(&str, &str, f64)] = &[
    (
        "catch_returns_through_finally",
        "export function got(): number { try { throw null; } catch { return 5; } finally { } }",
        5.0,
    ),
    (
        "catch_returns_a_number_through_finally",
        "export function got(): number { try { throw 1; } catch { return 5; } finally { } }",
        5.0,
    ),
    (
        "return_through_finally",
        "export function got(): number { try { return 1; } finally { } }",
        1.0,
    ),
    (
        "nested_finally_returns",
        "export function got(): number { try { try { throw 1; } finally { return 3; } } \
         catch { return 4; } }",
        3.0,
    ),
    (
        "finally_runs_after_a_return",
        "export function got(): number { let n = 0; try { n = 1; return n + 10; } finally { n = 7; } }",
        11.0,
    ),
];

#[test]
fn the_finally_forms_keep_their_node_values() {
    for (index, (label, source, expected)) in FINALLY_FORMS.iter().enumerate() {
        assert_generated_matches_node(
            label,
            &format!("rv2_decl_finally_form_{index}"),
            source,
            *expected,
        );
    }
}

const UNKNOWN_INDEX_CALLEE: &str = r"
function f(): number { return 3; }
function h(a: (() => number)[], i: number): number {
  return a?.[i]?.() ?? 5;
}
export function got(): number { return h([f], 0); }
";

const UNKNOWN_INDEX_CALLEE_MISS: &str = r"
function f(): number { return 3; }
function h(a: (() => number)[], i: number): number {
  return a?.[i]?.() ?? 5;
}
export function got(): number { return h([f], 1); }
";

#[test]
fn an_unknown_index_is_refused_because_the_crate_cannot_bounds_check_it() {
    assert_eq!(
        node_number("unknown_index_in_range", UNKNOWN_INDEX_CALLEE, "got()"),
        3.0,
        "node reads the element at offset 0"
    );
    assert_eq!(
        node_number(
            "unknown_index_out_of_range",
            UNKNOWN_INDEX_CALLEE_MISS,
            "got()"
        ),
        5.0,
        "node yields undefined past the end of the literal and falls back to 5"
    );
    for (label, source) in [
        ("unknown_index_in_range", UNKNOWN_INDEX_CALLEE),
        ("unknown_index_out_of_range", UNKNOWN_INDEX_CALLEE_MISS),
    ] {
        assert_refusal(label, source, "E0416", "the generated crate would panic");
    }
}

const KNOWN_ABSENT_INDEX: &[(&str, &str)] = &[
    (
        "literal_index_past_the_end",
        "function f(): number { return 3; }\n\
         function h(a: (() => number)[]): number { return a?.[1]?.() ?? 5; }\n\
         export function got(): number { return h([f]); }",
    ),
    (
        "negative_literal_index",
        "function f(): number { return 3; }\n\
         function h(a: (() => number)[]): number { return a?.[-1]?.() ?? 5; }\n\
         export function got(): number { return h([f], -1); }",
    ),
    (
        "empty_array_literal",
        "function h(a: (() => number)[]): number { return a?.[0]?.() ?? 5; }\n\
         export function got(): number { return h([]); }",
    ),
];

#[test]
fn a_known_out_of_range_index_is_still_an_absent_element() {
    for (label, source) in KNOWN_ABSENT_INDEX {
        assert_refusal(
            label,
            source,
            "E0416",
            "known to hold fewer elements than the index reads",
        );
    }
}

const SINGLE_RETURN_FUNCTION_CYCLE: &str = r"
function f(): number { return 3; }
function h(xs: (() => number)[]): number { return xs?.[0]?.() ?? 5; }
function a(): (() => number)[] { return b(); }
function b(): (() => number)[] { return a(); }
function unused(): number { return h(a()); }
export function got(): number { return 5; }
";

#[test]
fn a_cycle_through_single_return_functions_terminates() {
    assert_eq!(
        node_number("single_return_cycle", SINGLE_RETURN_FUNCTION_CYCLE, "got()"),
        5.0,
        "node never runs the cyclic helpers"
    );
    let out = compile(SINGLE_RETURN_FUNCTION_CYCLE);
    assert!(
        !out.has_errors(),
        "the cyclic helpers must not be refused; got {:?}",
        out.diagnostics
    );
    assert!(
        out.rust_source.is_some(),
        "an accepted source must emit rust"
    );
}

const REASSIGNED_THROWING_CLOSURE_INITIALIZER: &str = r"
class C {
  x: number = (() => {
    let f = () => 5;
    f = () => { throw new Error('x'); };
    return f();
  })();
}
export function got(): number { try { return new C().x; } catch { return 9; } }
";

const DIRECT_THROWING_CLOSURE_INITIALIZER: &str = r"
class C {
  x: number = (() => {
    let f = () => { throw new Error('x'); };
    return f();
  })();
}
export function got(): number { try { return new C().x; } catch { return 9; } }
";

#[test]
fn a_reassigned_closure_field_initializer_is_refused() {
    for (label, source) in [
        (
            "reassigned_closure",
            REASSIGNED_THROWING_CLOSURE_INITIALIZER,
        ),
        ("direct_closure", DIRECT_THROWING_CLOSURE_INITIALIZER),
    ] {
        assert_eq!(
            node_number(label, source, "got()"),
            9.0,
            "{label}: node throws inside the field initializer"
        );
        assert_refusal(label, source, "E0416", "contains a closure that throws");
    }
}

const CLOSURE_KILLS_THE_ALIAS: &str = r"
function f(flag: boolean): number {
  const items: number[] = [1, 2];
  const other: number[] = [9, 9];
  let alias: number[] = other;
  const cb = (): void => { alias = other; };
  if (flag) { alias = items; }
  class C { read(): number { return items[0]; } }
  const c = new C();
  cb();
  const d: number[] = alias;
  d[0] = 7;
  return c.read() * 1000 + items[0] * 100 + d[0];
}
export function got(): number { return f(true); }
";

#[test]
fn an_alias_reassigned_by_a_closure_keeps_its_node_value() {
    assert_generated_matches_node(
        "closure_kills_the_alias",
        "rv2_decl_closure_kill",
        CLOSURE_KILLS_THE_ALIAS,
        1107.0,
    );
}
