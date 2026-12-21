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
    let dir = std::env::temp_dir().join(format!("ts_aot_cr_flow_{}_{label}", std::process::id()));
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
        "the source must compile; got {:?}",
        out.diagnostics
    );
    let rust = out.rust_source.expect("rust_source");
    let main = format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\n\
         struct NoHost;\nimpl Host for NoHost {{}}\n\n\
         fn main() {{\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    \
         assert_eq!({package}::got(&ctx), {expected:?}_f64, \"the generated crate must produce the \
         value node --experimental-strip-types produces\");\n    println!(\"ok\");\n}}\n"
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

const CLOSURE_ASSIGNMENT_NOOP_AT_DEFINITION: &str = r"
function f(): number {
  const items: number[] = [1, 2];
  const other: number[] = [9, 9];
  let alias: number[] = items;
  const cb = (): void => { alias = items; };
  class C { read(): number { return items[0]; } }
  const c = new C();
  alias = other;
  cb();
  alias[0] = 7;
  return c.read();
}
export function got(): number { return f(); }
";

#[test]
fn a_closure_assignment_that_is_a_noop_at_definition_time_still_refuses() {
    assert_refusal(
        CLOSURE_ASSIGNMENT_NOOP_AT_DEFINITION,
        "E0419",
        "modified in the enclosing function after the class is constructed",
    );
}

const LOOP_AFTER_A_SKIPPED_LOOP: &str = r"
function f(): number {
  const box: number[] = [1];
  class C { read(): number { return box[0]; } }
  while (false) { while (true) { } }
  for (let i = 0; i < 1; i++) {
    box[0] = 7;
    const c = new C();
  }
  return 0;
}
export function got(): number { return f(); }
";

#[test]
fn a_loop_keeps_one_identity_across_the_mutation_and_construction_scans() {
    assert_refusal(
        LOOP_AFTER_A_SKIPPED_LOOP,
        "E0419",
        "modified in the enclosing function after the class is constructed",
    );
}

const HINT_IN_AN_UNREACHABLE_WHILE: &str = r"
class K {
  v: number = 0;
  m(a) { while (false) { this.v = a; } return this.v; }
}
export function got(): number { return new K().m(1); }
";

const HINT_IN_AN_UNREACHABLE_FOR_BODY: &str = r"
class K {
  v: number = 0;
  m(a) { for (let i = 0; false; i++) { this.v = a; } return this.v; }
}
export function got(): number { return new K().m(1); }
";

const HINT_IN_AN_UNREACHABLE_FOR_UPDATE: &str = r"
class K {
  v: number = 0;
  m(a) { for (let i = 0; false; (this.v = a, i++)) { } return this.v; }
}
export function got(): number { return new K().m(1); }
";

const HINT_IN_A_REACHABLE_WHILE: &str = r"
class K {
  v: number = 0;
  m(a, n: number) { while (n > 0) { this.v = a; n = n - 1; } return this.v; }
}
export function got(): number { return new K().m(3, 1); }
";

#[test]
fn a_hint_from_an_unreachable_loop_body_is_ignored() {
    assert_refusal(
        HINT_IN_AN_UNREACHABLE_WHILE,
        "E0405",
        "parameter `a` has no type annotation",
    );
    assert_refusal(
        HINT_IN_AN_UNREACHABLE_FOR_BODY,
        "E0405",
        "parameter `a` has no type annotation",
    );
    assert_refusal(
        HINT_IN_AN_UNREACHABLE_FOR_UPDATE,
        "E0405",
        "parameter `a` has no type annotation",
    );
}

#[test]
fn a_hint_from_a_reachable_loop_body_is_kept() {
    assert_generated_matches_node(
        "loop_hint",
        "cr_flow_loop_hint",
        HINT_IN_A_REACHABLE_WHILE,
        "got()",
    );
}

const CALLBACK_ALIAS_REPLACED_INSIDE_THE_METHOD: &str = r"
class C {
  x: number = 0;
  m(cb: () => number): number { this.x = 1; return cb(); }
  k(first: () => number, flag: boolean): number {
    let alias: () => number = first;
    if (flag) { alias = (): number => 0; }
    return this.m(alias);
  }
}
export function f(cs: C[]): number {
  return cs[0].k((): number => { cs[0] = new C(); return 0; }, true);
}
";

#[test]
fn a_retained_callback_body_keeps_its_caller_origin() {
    assert_refusal(
        CALLBACK_ALIAS_REPLACED_INSIDE_THE_METHOD,
        "E0419",
        "may reassign",
    );
}

const TERNARY_ARRAY_RETURN: &str = r"
export function pick(flag: boolean): number[] { return flag ? [1, 2] : [3, 4]; }
";

#[test]
fn a_declared_array_return_type_reaches_both_ternary_arms() {
    let yes = node_output(
        "ternary_yes",
        TERNARY_ARRAY_RETURN,
        "pick(true).join(\",\")",
    );
    let no = node_output(
        "ternary_no",
        TERNARY_ARRAY_RETURN,
        "pick(false).join(\",\")",
    );
    let out = compile(TERNARY_ARRAY_RETURN);
    assert!(
        !out.has_errors(),
        "a declared array return type must compile through both ternary arms; got {:?}",
        out.diagnostics
    );
    let rust = out.rust_source.expect("rust_source");
    let main = format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\n\
         struct NoHost;\nimpl Host for NoHost {{}}\n\n\
         fn join(values: &ts_aot_runtime::Array<'_, f64>) -> String {{\n    \
         values.contents().iter().map(std::string::ToString::to_string).collect::<Vec<_>>().join(\",\")\n}}\n\n\
         fn main() {{\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    \
         assert_eq!(join(&cr_flow_ternary::pick(&ctx, true)), \"{yes}\");\n    \
         assert_eq!(join(&cr_flow_ternary::pick(&ctx, false)), \"{no}\");\n    \
         println!(\"ok\");\n}}\n"
    );
    let stdout = run_generated_crate("cr_flow_ternary", &rust, &main);
    assert!(stdout.contains("ok"), "got stdout:\n{stdout}");
}

const PARAMETER_TARGET_READS_MAYBE_UNDEFINED: &str = r"
export function f(x: number): number {
  const arr: (number | undefined)[] = [1, undefined];
  var [x] = arr;
  return x;
}
";

const PARAMETER_TARGET_READS_AN_OPTIONAL_ELEMENT: &str = r"
function f(x: number | undefined): number {
  const arr: number[] = [7];
  var [x] = arr;
  if (x === undefined) { return 1; }
  return x;
}
export function got(): number { return f(undefined); }
";

#[test]
fn an_existing_parameter_takes_the_full_destructured_read_type() {
    assert_refusal(
        PARAMETER_TARGET_READS_MAYBE_UNDEFINED,
        "P0018",
        "the existing binding it writes is not optional",
    );
    assert_generated_matches_node(
        "param_target",
        "cr_flow_param_target",
        PARAMETER_TARGET_READS_AN_OPTIONAL_ELEMENT,
        "f(undefined)",
    );
}

const SEQUENCE_ITEMS_ONLY_READ_THE_ARRAY: &str = r"
function f(): number {
  const row0: number[] = [1];
  const row1: number[] = [2];
  const grid: number[][] = [row0, row1];
  let out: number = 0;
  {
    let first: number[] = [];
    let picked: number[] = [];
    ([first] = grid, [picked] = grid);
    out = first.length + picked.length;
  }
  return out;
}
export function got(): number { return f(); }
";

#[test]
fn sequence_items_that_only_read_the_array_keep_the_presence_proof() {
    assert_generated_matches_node(
        "sequence_read",
        "cr_flow_sequence_read",
        SEQUENCE_ITEMS_ONLY_READ_THE_ARRAY,
        "f()",
    );
}

const SEQUENCE_ITEM_REBINDS_THE_ARRAY_BEFORE_THE_READ: &str = r"
function f(): number {
  let arr: number[] = [1];
  const other: number[] = [];
  let first: number | null | undefined = 0;
  ([arr] = [other], [first] = arr);
  return first == null ? 1 : 2;
}
export function got(): number { return f(); }
";

#[test]
fn a_sequence_item_that_rebinds_the_array_invalidates_its_presence_proof() {
    let expected = node_number(
        "sequence_rebind",
        SEQUENCE_ITEM_REBINDS_THE_ARRAY_BEFORE_THE_READ,
        "f()",
    );
    assert_eq!(
        expected, 1.0,
        "node --experimental-strip-types reads the empty array the first sequence item stored into \
         `arr`, so `first` is undefined and f returns 1"
    );
    let out = compile(SEQUENCE_ITEM_REBINDS_THE_ARRAY_BEFORE_THE_READ);
    assert!(
        !out.has_errors(),
        "the source must compile; got {:?}",
        out.diagnostics
    );
    let rust = out.rust_source.expect("rust_source");
    let norm: String = rust.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        norm.contains("__ts_aot_array_get::<f64>(__ts_array,__ts_index)"),
        "the first sequence item rebinds `arr` to an empty array, so the later item must read the \
         element fallibly; got:\n{rust}"
    );
    assert!(
        !norm.contains("__ts_aot_array_get_or_default::<f64>"),
        "the presence proof recorded for `arr` before the sequence is stale once a sequence item \
         writes `arr`, so the read must not use the infallible accessor; got:\n{rust}"
    );
    let main = format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\n\
         struct NoHost;\nimpl Host for NoHost {{}}\n\n\
         fn main() {{\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    \
         assert_eq!(cr_flow_sequence_rebind::got(&ctx), {expected:?}_f64, \"the generated crate \
         must produce the value node --experimental-strip-types produces\");\n    \
         println!(\"ok\");\n}}\n"
    );
    let stdout = run_generated_crate("cr_flow_sequence_rebind", &rust, &main);
    assert!(stdout.contains("ok"), "got stdout:\n{stdout}");
}

const CALL_IN_THE_SURVIVING_BRANCH: &str = r"
export function f(): number {
  let n: number | undefined = 1;
  const zero = () => { n = undefined; };
  if (n === undefined) { return 1; } else { zero(); }
  if (n === undefined) { return 2; }
  return n + 10;
}
export function got(): number { return f(); }
";

#[test]
fn a_call_in_the_surviving_branch_keeps_the_binding_optional() {
    assert_generated_matches_node(
        "surviving_call",
        "cr_flow_surviving",
        CALL_IN_THE_SURVIVING_BRANCH,
        "got()",
    );
}

const ORDINARY_STATIC_METHOD_WITH_ACCESSOR_PREFIX: &str = r"
function f(): number {
  const base: number = 5;
  class C {
    static __get_value(): number { return base; }
  }
  return C.__get_value();
}
export function got(): number { return f(); }
";

const ORDINARY_STATIC_METHOD_WITH_ACCESSOR_PREFIX_IN_CLOSURE: &str = r"
class C {
  static __get_value(): number { return 7; }
}
export function got(): number {
  const call = (): number => C.__get_value();
  return call();
}
";

#[test]
fn an_ordinary_static_method_using_an_accessor_prefix_is_registered() {
    assert_generated_matches_node(
        "accessor_prefix",
        "cr_flow_accessor",
        ORDINARY_STATIC_METHOD_WITH_ACCESSOR_PREFIX,
        "got()",
    );
    assert_generated_matches_node(
        "accessor_prefix_closure",
        "cr_flow_accessor_closure",
        ORDINARY_STATIC_METHOD_WITH_ACCESSOR_PREFIX_IN_CLOSURE,
        "got()",
    );
}

const FINALLY_INCLUDES_AN_UNHANDLED_THROW: &str = r"
function f(flag: boolean): number {
  const items: number[] = [1, 2];
  const other: number[] = [9, 9];
  let alias: number[] = other;
  class C { read(): number { return items[0]; } }
  const c = new C();
  try {
    alias = items;
    if (flag) { throw 1; }
    alias = other;
  } finally {
    alias[0] = 9;
  }
  return c.read();
}
export function got(): number { return f(true); }
";

#[test]
fn a_finally_body_entered_from_an_unhandled_throw_keeps_the_alias_facts() {
    assert_refusal(
        FINALLY_INCLUDES_AN_UNHANDLED_THROW,
        "E0419",
        "modified in the enclosing function after the class is constructed",
    );
}

const FIELD_INIT_ARITHMETIC: &str = r"
class C { x: number = 1 + 2; }
export function got(): number { return new C().x; }
";

const FIELD_INIT_CALL: &str = r"
function g(): number { return 3; }
class C { x: number = g(); }
export function got(): number { return new C().x; }
";

const FIELD_INIT_CLOSURE: &str = r"
class C { f: () => number = (): number => 5.0; }
export function got(): number { return new C().f(); }
";

const FIELD_INIT_RUNS_AT_CONSTRUCTION: &str = r"
let count: number = 0;
function bump(): number { count = count + 1; return count; }
class C { x: number = bump(); }
export function got(): number { new C(); const c = new C(); return c.x * 10 + count; }
";

const FIELD_INIT_DECLARATION_ORDER: &str = r"
const log: number[] = [];
function mark(v: number): number { log.push(v); return v; }
class C { a: number = mark(1); b: number = mark(2); }
export function got(): number { new C(); return log[0] * 10 + log[1]; }
";

const FIELD_INIT_READS_THIS: &str = r"
class C { a: number = 1; b: number = this.a + 1; }
export function got(): number { return new C().b; }
";

const SUBCLASS_FIELD_INIT_READS_THIS: &str = r"
class A { v: number = 1; }
class B extends A { w: number = this.v + 1; }
export function got(): number { return new B().w; }
";

const LOCAL_CLASS_FIELD_INIT_CLOSURE: &str = r"
export function got(): number { class L { x: number = 1 + 2; } return new L().x; }
";

const FIELD_INIT_THROWS: &str = r"
function boom(): number { throw 1; }
class C { x: number = boom(); }
export function got(): number { new C(); return 1; }
";

#[test]
fn a_module_level_instance_field_initializer_is_lowered() {
    assert_generated_matches_node(
        "field_arith",
        "cr_flow_field_arith",
        FIELD_INIT_ARITHMETIC,
        "got()",
    );
    assert_generated_matches_node("field_call", "cr_flow_field_call", FIELD_INIT_CALL, "got()");
    assert_generated_matches_node(
        "field_closure",
        "cr_flow_field_closure",
        FIELD_INIT_CLOSURE,
        "got()",
    );
}

#[test]
fn a_module_level_instance_field_initializer_runs_at_construction() {
    assert_generated_matches_node(
        "field_construction",
        "cr_flow_field_construction",
        FIELD_INIT_RUNS_AT_CONSTRUCTION,
        "got()",
    );
}

#[test]
fn module_level_instance_field_initializers_keep_their_declaration_order() {
    assert_generated_matches_node(
        "field_order",
        "cr_flow_field_order",
        FIELD_INIT_DECLARATION_ORDER,
        "got()",
    );
}

#[test]
fn an_instance_field_initializer_that_reads_the_instance_is_refused() {
    assert_refusal(
        FIELD_INIT_READS_THIS,
        "E0419",
        "reads the instance it is stored in",
    );
    assert_refusal(
        SUBCLASS_FIELD_INIT_READS_THIS,
        "E0419",
        "reads the instance it is stored in",
    );
}

#[test]
fn a_throwing_instance_field_initializer_is_refused() {
    assert_refusal(FIELD_INIT_THROWS, "E0416", "propagates no error type");
}

#[test]
fn a_local_class_field_initializer_still_lowers() {
    assert_generated_matches_node(
        "local_field_closure",
        "cr_flow_local_field",
        LOCAL_CLASS_FIELD_INIT_CLOSURE,
        "got()",
    );
}
