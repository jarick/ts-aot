use std::sync::atomic::{AtomicU64, Ordering};

use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};
use ts_aot_test_support::run_generated_crate;

static NODE_FIXTURE_COUNTER: AtomicU64 = AtomicU64::new(0);

struct NodeFixtureDirectory(std::path::PathBuf);

impl Drop for NodeFixtureDirectory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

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

fn node_script_output(label: &str, source: &str, tail: &str) -> String {
    let counter = NODE_FIXTURE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_cr_decl_{}_{}_{}_{}",
        std::process::id(),
        label,
        counter,
        nanos
    ));
    std::fs::create_dir(&dir).expect("create the node fixture directory exclusively");
    let _directory = NodeFixtureDirectory(dir.clone());
    let file = dir.join("fixture.ts");
    std::fs::write(&file, format!("{source}\n{tail}\n")).expect("write the node fixture");
    let output = std::process::Command::new("node")
        .arg("--experimental-strip-types")
        .arg(&file)
        .output()
        .expect("run node --experimental-strip-types");
    assert!(
        output.status.success(),
        "node --experimental-strip-types must run the fixture;\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn node_output(label: &str, source: &str, expression: &str) -> String {
    node_script_output(label, source, &format!("console.log({expression});"))
}

fn node_number(label: &str, source: &str, expression: &str) -> f64 {
    let printed = node_output(label, source, expression);
    printed.parse::<f64>().unwrap_or_else(|_| {
        panic!(
            "node --experimental-strip-types must print a number for `{expression}`; got:\n{printed}"
        )
    })
}

fn assert_generated_number_matches_node(
    label: &str,
    package: &str,
    source: &str,
    call: &str,
    rust_args: &str,
) -> f64 {
    let expected = node_number(label, source, call);
    let out = compile(source);
    assert!(
        !out.has_errors(),
        "the source must compile; got {:?}",
        out.diagnostics
    );
    let rust = out.rust_source.expect("rust_source");
    let main = format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\n\
         struct NoHost;\nimpl Host for NoHost {{}}\n\n\
         fn main() {{\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    \
         assert_eq!({package}::got(&ctx{rust_args}) as f64, {expected:?}_f64, \"the generated crate \
         must produce the value node --experimental-strip-types produces\");\n    println!(\"ok\");\n}}\n"
    );
    let stdout = run_generated_crate(package, &rust, &main);
    assert!(stdout.contains("ok"), "got stdout:\n{stdout}");
    expected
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

fn normalized(rust: &str) -> String {
    rust.chars().filter(|c| !c.is_whitespace()).collect()
}

const GENERATOR_YIELD_NULL_ONLY: &str = r"
export function* g(): Generator<number | null> { yield null; }
export function got(): number {
  for (const v of g()) { if (v === null) { return 1; } }
  return 2;
}
";

const GENERATOR_METHOD_YIELD_NULL_ONLY: &str = r"
class C {
  *m(): Generator<number | null> { yield null; }
}
export function got(): number {
  for (const v of new C().m()) { if (v === null) { return 1; } }
  return 2;
}
";

const GENERATOR_YIELD_NULL_AND_NUMBER: &str = r"
function* g(): Generator<number | null> { yield null; yield 1; }
export function got(): number {
  let n = 0;
  for (const v of g()) { n = n + (v === null ? 1 : 0); }
  return n;
}
";

const GENERATOR_YIELD_UNDEFINED_AND_NUMBER: &str = r"
function* g(): Generator<number | undefined> { yield undefined; yield 1; }
export function got(): number {
  let n = 0;
  for (const v of g()) { n = n + (v === undefined ? 1 : 0); }
  return n;
}
";

const GENERATOR_METHOD_YIELD_NULL_AND_NUMBER: &str = r"
class C {
  *m(): Generator<number | null> { yield null; yield 7; }
}
export function got(): number {
  let n = 0;
  for (const v of new C().m()) { n = n + (v === null ? 100 : 0) + (v === null ? 0 : 7); }
  return n;
}
";

const GENERATOR_YIELD_PLAIN_NUMBER: &str = r"
function* g(): Generator<number> { yield 1; yield 2; }
export function got(): number {
  let n = 0;
  for (const v of g()) { n = n + v; }
  return n;
}
";

const ASYNC_GENERATOR_YIELD_NULL_AND_NUMBER: &str = r"
async function* g(): AsyncGenerator<number | null> { yield null; yield 1; }
export async function got(): Promise<number> {
  let n = 0;
  for await (const v of g()) { n = n + (v === null ? 1 : 0); }
  return n;
}
";

const GENERATOR_OPTIONAL_COMPLETION: &str = r"
export function* g(): Generator<number | null> { yield null; return 1; }
";

const GENERATOR_PLAIN_COMPLETION: &str = r"
export function* g(): Generator<number> { yield 1; return 2; }
";

const FIELD_ARRAY_OF_CALLBACKS: &str = r"
class C {
  callbacks: ((n: i64) => i64)[] = [n => n];
}
export function got(): i64 { return new C().callbacks[0](3); }
";

const LOCAL_CLASS_FIELD_ARRAY_OF_CALLBACKS: &str = r"
export function got(): i64 {
  class C { callbacks: ((n: i64) => i64)[] = [n => n]; }
  return new C().callbacks[0](3);
}
";

const FINALLY_AFTER_A_HANDLED_RE_THROW: &str = r"
export function got(flag: boolean): number {
  const items: number[] = [1, 2];
  const other: number[] = [9, 9];
  let alias: number[] = other;
  class C { read(): number { return items[0]; } }
  const c = new C();
  try {
    if (flag) { throw 1; }
  } catch (e) {
    alias = items;
    if (flag) { throw e; }
    alias = other;
  } finally {
  }
  alias[0] = 9;
  return c.read();
}
";

const SWITCH_SELECTOR_AFTER_A_MATCH: &str = r"
class C {
  f: () => number = (): number => {
    const boom = (): number => { throw 1; };
    switch (1) { case 1: break; case boom(): break; }
    return 1;
  };
}
export function got(): number { return new C().f(); }
";

const SWITCH_SELECTOR_BEFORE_A_MATCH: &str = r"
class C {
  f: () => number = (): number => {
    const boom = (): number => { throw 1; };
    switch (1) { case boom(): break; case 1: break; }
    return 1;
  };
}
export function got(): number { return new C().f(); }
";

const SWITCH_BODY_BY_FALLTHROUGH: &str = r"
class C {
  f: () => number = (): number => {
    const boom = (): number => { throw 1; };
    switch (1) { case 1: case 2: boom(); break; }
    return 1;
  };
}
export function got(): number { return new C().f(); }
";

const ASSIGNMENT_JOIN_KEEPS_THE_PARAMETER_ROOT: &str = r"
export function f(items: number[], flag: boolean): number {
  const captured = items;
  class C { read(): number { return captured[0]; } }
  const c = new C();
  if (flag) { items = [0]; }
  items[0] = 1;
  return c.read();
}
export function got(): number { return f([1, 2], false); }
";

const CLOSURE_ASSIGNMENT_RESOLVED_AT_THE_CALL_SITE: &str = r"
export function got(): number {
  const items: number[] = [1, 2];
  const other: number[] = [9, 9];
  let alias: number[] = other;
  let source: number[] = other;
  const cb = (): void => { alias = source; };
  alias = items;
  source = items;
  class C { read(): number { return items[0]; } }
  const c = new C();
  cb();
  alias[0] = 7;
  return c.read();
}
";

const NESTED_INDEX_OVER_A_LOCAL_ROW: &str = r"
type Cb = () => number;
function invoke(xs: Cb[][]): number { return xs[0][0]?.() ?? -1; }
export function got(): number {
  const row: Cb[] = [(): number => 5];
  return invoke([row]);
}
";

const NESTED_INDEX_WITH_A_MISSING_ELEMENT: &str = r"
type Cb = () => number;
function invoke(xs: Cb[][]): number { return xs[0][1]?.() ?? -1; }
export function got(): number {
  const row: Cb[] = [(): number => 5];
  return invoke([row]);
}
";

#[test]
fn an_annotated_generator_keeps_its_declared_yield_type() {
    assert_eq!(
        node_number("generator_yield", GENERATOR_YIELD_NULL_ONLY, "got()"),
        1.0,
        "node --experimental-strip-types sees the yielded null, so `v === null` holds"
    );
    let out = compile(GENERATOR_YIELD_NULL_ONLY);
    assert!(
        !out.has_errors(),
        "an annotated generator must compile; got {:?}",
        out.diagnostics
    );
    let norm = normalized(&out.rust_source.expect("rust_source"));
    assert!(
        norm.contains("is_none()"),
        "the declared `Generator<number | null>` yield type must make `v === null` reach the \
         generated crate; got:\n{norm}"
    );
    assert!(
        !norm.contains("if(false)"),
        "the yield type must not be widened to `undefined`, which folds `v === null` to false; \
         got:\n{norm}"
    );
    assert!(
        norm.contains("yield_(::core::option::Option::None)") && !norm.contains("yield_(())"),
        "the yielded `null` must be emitted as the declared item type's absent value \
         (`Option::None`), not as `()`; got:\n{norm}"
    );
    assert_eq!(
        assert_generated_number_matches_node(
            "generator_yield",
            "cr_decl_generator_yield",
            GENERATOR_YIELD_NULL_ONLY,
            "got()",
            "",
        ),
        1.0
    );
    let method = compile(GENERATOR_METHOD_YIELD_NULL_ONLY);
    assert!(
        !method.has_errors(),
        "an annotated generator method must compile; got {:?}",
        method.diagnostics
    );
    let norm = normalized(&method.rust_source.expect("rust_source"));
    assert!(
        norm.contains("is_none()"),
        "an annotated generator method must keep its declared yield type too; got:\n{norm}"
    );
    assert!(
        !norm.contains("if(false)"),
        "an annotated generator method must not widen its yield type; got:\n{norm}"
    );
    assert_eq!(
        assert_generated_number_matches_node(
            "generator_method_yield",
            "cr_decl_generator_method_yield",
            GENERATOR_METHOD_YIELD_NULL_ONLY,
            "got()",
            "",
        ),
        1.0
    );
}

#[test]
fn a_generator_payload_uses_its_declared_item_type() {
    assert_eq!(
        assert_generated_number_matches_node(
            "generator_null_and_number",
            "cr_decl_generator_null_and_number",
            GENERATOR_YIELD_NULL_AND_NUMBER,
            "got()",
            "",
        ),
        1.0
    );
    assert_eq!(
        assert_generated_number_matches_node(
            "generator_undefined_and_number",
            "cr_decl_generator_undefined_and_number",
            GENERATOR_YIELD_UNDEFINED_AND_NUMBER,
            "got()",
            "",
        ),
        1.0
    );
    assert_eq!(
        assert_generated_number_matches_node(
            "generator_method_null_and_number",
            "cr_decl_generator_method_null_and_number",
            GENERATOR_METHOD_YIELD_NULL_AND_NUMBER,
            "got()",
            "",
        ),
        107.0
    );
    assert_eq!(
        assert_generated_number_matches_node(
            "generator_plain_number",
            "cr_decl_generator_plain_number",
            GENERATOR_YIELD_PLAIN_NUMBER,
            "got()",
            "",
        ),
        3.0
    );
}

#[test]
fn an_async_generator_payload_uses_its_declared_item_type() {
    let source = ASYNC_GENERATOR_YIELD_NULL_AND_NUMBER;
    assert_eq!(
        node_script_output(
            "async_generator_optional",
            source,
            "got().then((v) => console.log(v));"
        ),
        "1",
        "node --experimental-strip-types awaits the async generator and sees the yielded null"
    );
    let out = compile(source);
    assert!(
        !out.has_errors(),
        "an annotated async generator must compile; got {:?}",
        out.diagnostics
    );
    let rust = out.rust_source.expect("rust_source");
    let norm = normalized(&rust);
    assert!(
        norm.contains(
            "yield_(ts_aot_runtime::AsyncGenYield::yielded(::core::option::Option::None))"
        ),
        "the yielded `null` must reach the async producer as the declared item type's absent \
         value; got:\n{norm}"
    );
    let main = "use ts_aot_runtime::{Bump, Ctx, Host};\n\n\
         struct NoHost;\nimpl Host for NoHost {}\n\n\
         fn main() {\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx { arena: &bump, host: &host };\n    \
         let promise = ts_aot_runtime::__ts_aot_run_or_poll(\
         cr_decl_async_generator_optional::got(&ctx));\n    \
         assert_eq!(ts_aot_runtime::__ts_aot_await_value::<f64>(&promise), 1.0_f64, \
         \"the generated crate must produce the value node --experimental-strip-types produces\");\n    \
         println!(\"ok\");\n}\n";
    let stdout = run_generated_crate("cr_decl_async_generator_optional", &rust, main);
    assert!(stdout.contains("ok"), "got stdout:\n{stdout}");
}

#[test]
fn a_generator_completion_value_uses_its_declared_item_type() {
    let plain = compile(GENERATOR_PLAIN_COMPLETION);
    assert!(
        !plain.has_errors(),
        "a plain generator with a return value must compile; got {:?}",
        plain.diagnostics
    );
    let mut emitted = plain.rust_source.expect("rust_source");
    assert!(
        normalized(&emitted).contains("returnSome(2.0)"),
        "a plain generator return must map to `Some(2.0)`; got:\n{}",
        normalized(&emitted)
    );
    let main = "use ts_aot_runtime::{Bump, Ctx, GeneratorResult, Host};\n\n\
         struct NoHost;\nimpl Host for NoHost {}\n\n\
         fn main() {\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx { arena: &bump, host: &host };\n    \
         let mut g = cr_decl_generator_plain_completion::g(&ctx);\n    \
         assert_eq!(g.next(), GeneratorResult::Yielded(1.0));\n    \
         assert_eq!(g.next(), GeneratorResult::Done(Some(2.0)));\n    \
         println!(\"ok\");\n}\n";
    let stdout = run_generated_crate("cr_decl_generator_plain_completion", &emitted, main);
    assert!(stdout.contains("ok"), "got stdout:\n{stdout}");

    let optional = compile(GENERATOR_OPTIONAL_COMPLETION);
    assert!(
        !optional.has_errors(),
        "a generator with an optional item type and a return value must compile; got {:?}",
        optional.diagnostics
    );
    emitted = optional.rust_source.expect("rust_source");
    let main = "use ts_aot_runtime::{Bump, Ctx, GeneratorResult, Host};\n\n\
         struct NoHost;\nimpl Host for NoHost {}\n\n\
         fn main() {\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx { arena: &bump, host: &host };\n    \
         let mut g = cr_decl_generator_optional_completion::g(&ctx);\n    \
         assert_eq!(g.next(), GeneratorResult::Yielded(None));\n    \
         assert_eq!(g.next(), GeneratorResult::Done(Some(Some(1.0))));\n    \
         println!(\"ok\");\n}\n";
    let stdout = run_generated_crate("cr_decl_generator_optional_completion", &emitted, main);
    assert!(stdout.contains("ok"), "got stdout:\n{stdout}");
}

#[test]
fn a_field_array_of_callables_passes_its_element_type_to_the_closures() {
    assert_generated_number_matches_node(
        "field_array",
        "cr_decl_field_array",
        FIELD_ARRAY_OF_CALLBACKS,
        "got()",
        "",
    );
    assert_generated_number_matches_node(
        "local_class_field_array",
        "cr_decl_local_field_array",
        LOCAL_CLASS_FIELD_ARRAY_OF_CALLBACKS,
        "got()",
        "",
    );
}

#[test]
fn a_finally_join_does_not_leak_rethrow_roots_into_the_successor() {
    assert_generated_number_matches_node(
        "finally_rethrow",
        "cr_decl_finally_rethrow",
        FINALLY_AFTER_A_HANDLED_RE_THROW,
        "got(false)",
        ", false",
    );
}

#[test]
fn a_switch_selector_after_a_definite_match_is_not_evaluated() {
    assert_generated_number_matches_node(
        "switch_selector",
        "cr_decl_switch_selector",
        SWITCH_SELECTOR_AFTER_A_MATCH,
        "got()",
        "",
    );
}

#[test]
fn a_switch_selector_before_a_definite_match_and_a_fallthrough_body_are_still_checked() {
    assert_refusal(
        SWITCH_SELECTOR_BEFORE_A_MATCH,
        "E0416",
        "contains a closure that throws",
    );
    assert_refusal(
        SWITCH_BODY_BY_FALLTHROUGH,
        "E0416",
        "contains a closure that throws",
    );
}

#[test]
fn an_assignment_that_reaches_a_branch_join_keeps_the_implicit_root() {
    assert_eq!(
        node_number(
            "join_roots",
            ASSIGNMENT_JOIN_KEEPS_THE_PARAMETER_ROOT,
            "got()"
        ),
        1.0,
        "node --experimental-strip-types mutates the array the class captured when `flag` is false"
    );
    assert_refusal(
        ASSIGNMENT_JOIN_KEEPS_THE_PARAMETER_ROOT,
        "E0419",
        "modified in the enclosing function after the class is constructed",
    );
}

#[test]
fn a_closure_assignment_resolves_its_source_at_the_call_site() {
    assert_eq!(
        node_number(
            "closure_source",
            CLOSURE_ASSIGNMENT_RESOLVED_AT_THE_CALL_SITE,
            "got()"
        ),
        7.0,
        "node --experimental-strip-types assigns the call-site value of `source` to `alias`"
    );
    assert_refusal(
        CLOSURE_ASSIGNMENT_RESOLVED_AT_THE_CALL_SITE,
        "E0419",
        "modified in the enclosing function after the class is constructed",
    );
}

#[test]
fn a_nested_index_over_a_local_row_is_not_out_of_bounds() {
    assert_generated_number_matches_node(
        "nested_index",
        "cr_decl_nested_index",
        NESTED_INDEX_OVER_A_LOCAL_ROW,
        "got()",
        "",
    );
    assert_refusal(
        NESTED_INDEX_WITH_A_MISSING_ELEMENT,
        "E0416",
        "known to hold fewer elements than the index reads",
    );
}
