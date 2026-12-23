use std::sync::atomic::{AtomicU64, Ordering};

use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};
use ts_aot_test_support::{check_generated_crate, run_generated_crate, run_generated_crate_output};

static NODE_COUNTER: AtomicU64 = AtomicU64::new(0);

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
            emit: EmitStage::Crate,
            module: true,
        },
    )
}

fn emitted(source: &str) -> String {
    let out = compile(source);
    assert!(
        !out.has_errors(),
        "the source must compile through the full pipeline; got {:?}",
        out.diagnostics
    );
    out.rust_source
        .expect("emit-crate must populate rust_source")
}

fn compact(rust: &str) -> String {
    rust.chars().filter(|c| !c.is_whitespace()).collect()
}

fn node_prints(label: &str, source: &str) -> String {
    node_prints_call(label, source, "got()")
}

fn node_prints_call(label: &str, source: &str, call: &str) -> String {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_rd76_node_{}_{}_{}",
        std::process::id(),
        label,
        counter
    ));
    std::fs::create_dir_all(&dir).expect("create the node fixture directory");
    let _directory = NodeFixtureDirectory(dir.clone());
    let file = dir.join("fixture.ts");
    std::fs::write(&file, format!("{source}\nconsole.log(String({call}));\n"))
        .expect("write the node fixture");
    let output = std::process::Command::new("node")
        .arg("--experimental-strip-types")
        .arg(&file)
        .output()
        .expect("run node --experimental-strip-types");
    assert!(
        output.status.success(),
        "{label}: node --experimental-strip-types must run the fixture;\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn sync_main(package: &str) -> String {
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\nstruct NoHost;\nimpl Host for NoHost {{}}\n\n\
         fn main() {{\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    \
         println!(\"{{}}\", {package}::got(&ctx));\n}}\n"
    )
}

#[track_caller]
fn assert_matches_node(label: &str, source: &str, expected: &str) -> String {
    let node = node_prints(label, source);
    assert_eq!(
        node, expected,
        "{label}: the node oracle must produce the fixture's documented value"
    );
    let rust = emitted(source);
    check_generated_crate(label, &rust);
    let stdout = run_generated_crate(label, &rust, &sync_main(label));
    assert_eq!(
        stdout.trim(),
        node,
        "{label}: the generated crate must print what node --experimental-strip-types prints; \
         rust:\n{rust}"
    );
    rust
}

#[track_caller]
fn assert_refused(label: &str, source: &str, code: &str) -> DriverOutput {
    let out = compile(source);
    assert!(
        out.has_errors(),
        "{label}: the source must be refused; got {:?}",
        out.diagnostics
    );
    assert!(
        out.rust_source.is_none(),
        "{label}: a refused source must not emit a crate; got:\n{:?}",
        out.rust_source
    );
    assert!(
        out.diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code.as_str() == code),
        "{label}: the refusal must be reported as {code}; got {:?}",
        out.diagnostics
    );
    out
}

const GENERATOR_ELEMENT_INTO_A_NUMBER_PARAMETER: &str = "
function* gen(x: number): Generator<number> { yield x; }
function f(a: number): number { return a; }
export function got(): number { let n: i64 = 0; for (const v of gen(1.5)) { n = n + v; } return f(n); }
";

const SAME_NAME_INTEGER_METHOD_DECLARED_FIRST: &str = "
function* gen(x: number): Generator<number> { yield x; }
class A { f(a: i64): number { return a; } }
class B { f(a: number): number { return a; } }
export function got(): number { let n: i64 = 0; for (const v of gen(1.5)) { n = n + v; } return new B().f(n); }
";

const SAME_NAME_INTEGER_METHOD_DECLARED_LAST: &str = "
function* gen(x: number): Generator<number> { yield x; }
class B { f(a: number): number { return a; } }
class A { f(a: i64): number { return a; } }
export function got(): number { let n: i64 = 0; for (const v of gen(1.5)) { n = n + v; } return new A().f(n); }
";

const FREE_FUNCTION_SHADOWED_BY_A_METHOD_NAME: &str = "
function* gen(x: number): Generator<number> { yield x; }
class A { f(a: i64): number { return a; } }
class B { f(a: number): number { return a; } }
function f(a: number): number { return a; }
export function got(): number { let n: i64 = 0; for (const v of gen(1.5)) { n = n + v; } return new B().f(f(n)); }
";

const STATIC_GENERATOR_RECEIVER_COALESCE: &str = "
class Box { static *gen(): Generator<number> { yield 1.5; } }
function* gen2<T>(x: T): Generator<T> { yield x; }
export function got(): number { let acc: f64 = 0; for (const v of gen2(Box.gen().next().value ?? 2)) { acc = acc + (v as number); } return acc; }
";

const STATIC_GENERATOR_RECEIVER_COALESCE_DECLARED_LATE: &str = "
function* gen2<T>(x: T): Generator<T> { yield x; }
export function got(): number { let acc: f64 = 0; for (const v of gen2(Box.gen().next().value ?? 2)) { acc = acc + (v as number); } return acc; }
class Box { static *gen(): Generator<number> { yield 1.5; } }
";

const STATIC_GENERATOR_RECEIVER_TWO_CLASSES: &str = "
class A { static *gen(): Generator<number> { yield 1.5; } }
class B { static *gen(): Generator<number> { yield 2.5; } }
function* gen2<T>(x: T): Generator<T> { yield x; }
export function got(): number { let acc: f64 = 0; for (const v of gen2(B.gen().next().value ?? 2)) { acc = acc + (v as number); } return acc; }
";

const INSTANCE_GENERATOR_RECEIVER_COALESCE: &str = "
class Box { *gen(): Generator<number> { yield 1.5; } }
function* gen2<T>(x: T): Generator<T> { yield x; }
export function got(): number { let acc: f64 = 0; for (const v of gen2(new Box().gen().next().value ?? 2)) { acc = acc + (v as number); } return acc; }
";

const VARIABLE_GENERATOR_RECEIVER_COALESCE: &str = "
class Box { *gen(): Generator<number> { yield 1.5; } }
function* gen2<T>(x: T): Generator<T> { yield x; }
export function got(): number { let acc: f64 = 0; const b = new Box(); for (const v of gen2(b.gen().next().value ?? 2)) { acc = acc + (v as number); } return acc; }
";

const INHERITED_GENERATOR_RECEIVER_COALESCE: &str = "
class Base { *gen(): Generator<number> { yield 1.5; } }
class Derived extends Base { }
function* gen2<T>(x: T): Generator<T> { yield x; }
export function got(): number { let acc: f64 = 0; for (const v of gen2(new Derived().gen().next().value ?? 2)) { acc = acc + (v as number); } return acc; }
";

const THIS_GENERATOR_RECEIVER_COALESCE: &str = "
function* gen2<T>(x: T): Generator<T> { yield x; }
class Box {
  *gen(): Generator<number> { yield 1.5; }
  run(): number { let acc: f64 = 0; for (const v of gen2(this.gen().next().value ?? 2)) { acc = acc + (v as number); } return acc; }
}
export function got(): number { return new Box().run(); }
";

const GENERATOR_REASSIGNED_DECLARED: &str = "
function* gen(): Generator<number> { yield 1.5; }
export function got(): number { let g: Generator<number> = gen(); g = gen(); return g.next().value ?? 0; }
";

const GENERATOR_REASSIGNED_INFERRED: &str = "
function* gen(): Generator<number> { yield 1.5; }
export function got(): number { let x = gen(); x = gen(); return x.next().value ?? 0; }
";

const GENERATOR_REASSIGNED_GENERIC: &str = "
function* gen<T>(x: T): Generator<T> { yield x; }
export function got(): number { let g: Generator<number> = gen(1.5); g = gen(1.5); return g.next().value ?? 0; }
";

const GENERATOR_REASSIGNED_UNION: &str = "
function* gen(): Generator<number> { yield 1.5; }
export function got(): number { let x: Generator<number> | undefined = gen(); x = gen(); return x.next().value ?? 0; }
";

const GENERATOR_INTO_A_UNION_PLACE: &str = "
function* gen(): Generator<number> { yield 1.5; }
export function got(): number { let x: Generator<number> | undefined = gen(); return x.next().value ?? 0; }
";

const WIDENED_KEY_INTO_A_RECORD: &str = "
function* gen(x: number): Generator<number> { yield x; }
export function got(): number {
  const m: Record<string, number> = { a: 1 };
  let n: i64 = 0;
  for (const v of gen(1.5)) { n = n + v; }
  return m[n];
}
";

const GENERATOR_INTO_A_NULLABLE_UNION_PLACE: &str = "
function* gen(): Generator<number> { yield 1.5; }
export function got(): number { let x: Generator<number> | null = gen(); return x.next().value ?? 0; }
";

const GENERATOR_INTO_A_CHECKED_UNION_PLACE: &str = "
function* gen(): Generator<number> { yield 1.5; }
export function got(): number { let x: Generator<number> | undefined = gen(); if (x === undefined) { return 0; } return x.next().value ?? 0; }
";

const GENERATOR_INTO_AN_ERASED_PRIMITIVE_UNION_PLACE: &str = "
function* gen(): Generator<number> { yield 1.5; }
export function got(): number { let x: number | string = gen(); return 0; }
";

const GENERATOR_IDENTITY_ASSIGNMENT: &str = "
function* gen(): Generator<number> { yield 1.5; }
export function got(): number { let x = gen(); x = x; return 0; }
";

const GENERATOR_IDENTITY_ASSIGNMENT_EXPRESSION: &str = "
function* gen(): Generator<number> { yield 1.5; }
export function got(): number { let x = gen(); let y = (x = x); return 0; }
";

const GENERATOR_DECLARED_COPY: &str = "
function* gen(): Generator<number> { yield 1.5; }
export function got(): number { let a = gen(); let b: Generator<number> = a; return b.next().value ?? 0; }
";

const GENERATOR_INFERRED_COPY: &str = "
function* gen(): Generator<number> { yield 1.5; }
export function got(): number { let a = gen(); let b = a; return b.next().value ?? 0; }
";

const GENERATOR_OPTIONAL_PARAMETER: &str = "
function* gen(): Generator<number> { yield 1.5; }
function h(g?: Generator<number>): number { return 0; }
export function got(): number { return h(gen()); }
";

const GENERATOR_UNION_PARAMETER: &str = "
function* gen(): Generator<number> { yield 1.5; }
function h(g: Generator<number> | undefined): number { return 0; }
export function got(): number { return h(gen()); }
";

const GENERATOR_PARAMETER_ITERATED: &str = "
function* gen(): Generator<number> { yield 1.5; }
function h(g: Generator<number>): number { let acc = 0; for (const v of g) { acc = acc + v; } return acc; }
export function got(): number { return h(gen()); }
";

const GENERATOR_PARAMETER_CALLED_WITH_UNDEFINED: &str = "
function h(g: Iterator<number> | undefined): number { return 5; }
export function got(): number { return h(undefined); }
";

const GENERATOR_PARAMETER_NEVER_CALLED: &str = "
function h(g: Generator<number>): number { return 0; }
export function got(): number { return 0; }
";

const GENERATOR_PARAMETER_USED_BUT_NEVER_CALLED: &str = "
function h(g: Generator<number>): number { let acc = 0; for (const v of g) { acc = acc + v; } return acc; }
export function got(): number { return 0; }
";

const GENERATOR_INTO_AN_INLINE_NUMBER_UNION_PLACE: &str = "
function* gen(): Generator<number> { yield 1.5; }
export function got(): number {
  let x: Generator<number> | number = gen();
  if (typeof x === \"number\") { return 1; }
  return x.next().value ?? 0;
}
";

const GENERATOR_INTO_A_NUMBER_UNION_PLACE: &str = "
function* gen(): Generator<number> { yield 1.5; }
export function got(): number { let x: Generator<number> | number = gen(); return 0; }
";

const GENERATOR_INTO_A_VOID_UNION_PLACE: &str = "
function* gen(): Generator<number> { yield 1.5; }
export function got(): number { let x: Generator<number> | void = gen(); return 0; }
";

const GENERATOR_INTO_A_STRING_UNION_PLACE: &str = "
function* gen(): Generator<number> { yield 1.5; }
export function got(): number { let x: Generator<number> | string = gen(); return 0; }
";

const GENERATOR_INTO_A_CLASS_UNION_PLACE: &str = "
class Box { v: number = 1.5; }
function* gen(): Generator<number> { yield 1.5; }
export function got(): number { let x: Generator<number> | Box = gen(); return 0; }
";

const GENERATOR_INTO_AN_ERASED_PRIMITIVE_UNDEFINED_UNION_PLACE: &str = "
function* gen(): Generator<number> { yield 1.5; }
export function got(): number { let x: number | string | undefined = gen(); return 0; }
";

const GENERATOR_INTO_AN_ERASED_PRIMITIVE_NULL_UNION_PLACE: &str = "
function* gen(): Generator<number> { yield 1.5; }
export function got(): number { let x: number | string | null = gen(); return 0; }
";

const GENERATOR_UNION_LET_FROM_A_LOCAL: &str = "
function* gen(): Generator<number> { yield 1.5; }
export function got(): number { const g = gen(); let x: Generator<number> | undefined = g; return x.next().value ?? 0; }
";

const DECLARED_NUMBER_ARRAY_INDEX_WITH_A_WIDENED_PLACE: &str = "
function* gen(x: number): Generator<number> { yield x; }
export function get(): number {
  let n: number = 1.5;
  const a = [10, 20, 30];
  let k: i64 = 0;
  for (const v of gen(1.5)) { k = k + v; }
  return a[n];
}
";

#[test]
fn a_generator_element_flowing_into_a_number_parameter_is_not_refused() {
    let rust = assert_matches_node(
        "rd76_number_parameter",
        GENERATOR_ELEMENT_INTO_A_NUMBER_PARAMETER,
        "1.5",
    );
    let flat = compact(&rust);
    assert!(
        flat.contains("letmutn:f64=0.0"),
        "the accumulator must still widen to `f64`; got:\n{rust}"
    );
    assert!(
        !flat.contains("asi64"),
        "the widened place must not reach the call through `as i64`; got:\n{rust}"
    );
}

#[test]
fn a_same_named_integer_method_does_not_refuse_an_unrelated_receiver() {
    let rust = assert_matches_node(
        "rd76_same_name_integer_method",
        SAME_NAME_INTEGER_METHOD_DECLARED_FIRST,
        "1.5",
    );
    assert!(
        compact(&rust).contains("implB"),
        "the receiver must be the class that was written; got:\n{rust}"
    );
}

#[test]
fn a_same_named_integer_method_declared_last_is_refused_by_the_receiver_class() {
    let node = node_prints(
        "rd76_same_name_integer_method_node",
        SAME_NAME_INTEGER_METHOD_DECLARED_LAST,
    );
    assert_eq!(
        node, "1.5",
        "node keeps the fractional value across the call into `A.f`"
    );
    let out = assert_refused(
        "rd76_same_name_integer_method_last",
        SAME_NAME_INTEGER_METHOD_DECLARED_LAST,
        "E0518",
    );
    assert!(
        out.diagnostics.iter().any(|diagnostic| {
            diagnostic.code.as_str() == "E0518" && diagnostic.message.contains("truncate")
        }),
        "the mirror declaration order must resolve to the receiver's own class and refuse the \
         integer parameter; got {:?}",
        out.diagnostics
    );
}

#[test]
fn a_free_function_and_a_same_named_method_do_not_refuse_each_other() {
    let rust = assert_matches_node(
        "rd76_free_and_method_same_name",
        FREE_FUNCTION_SHADOWED_BY_A_METHOD_NAME,
        "1.5",
    );
    assert!(
        compact(&rust).contains("fnf<"),
        "the free function must still be emitted; got:\n{rust}"
    );
}

#[test]
fn a_static_generator_receiver_specializes_the_outer_generator() {
    let rust = assert_matches_node(
        "rd76_static_generator_receiver",
        STATIC_GENERATOR_RECEIVER_COALESCE,
        "1.5",
    );
    let flat = compact(&rust);
    assert!(
        !flat.contains("asi64"),
        "the coalesce result must not reach the generator through `as i64`; got:\n{rust}"
    );
    assert!(
        !flat.contains("Generator<i64>"),
        "the outer generator must be specialized at `f64`; got:\n{rust}"
    );
    assert!(
        flat.contains("x:f64"),
        "the specialization must pass `f64` into the generic generator; got:\n{rust}"
    );
}

#[test]
fn a_static_generator_receiver_declared_after_use_specializes_too() {
    let rust = assert_matches_node(
        "rd76_static_generator_receiver_late",
        STATIC_GENERATOR_RECEIVER_COALESCE_DECLARED_LATE,
        "1.5",
    );
    assert!(
        !compact(&rust).contains("Generator<i64>"),
        "a class declared after its use must still specialize at `f64`; got:\n{rust}"
    );
}

#[test]
fn a_static_generator_receiver_picks_the_written_class() {
    let rust = assert_matches_node(
        "rd76_static_generator_two_classes",
        STATIC_GENERATOR_RECEIVER_TWO_CLASSES,
        "2.5",
    );
    assert!(
        !compact(&rust).contains("Generator<i64>"),
        "the written class's generator must specialize at `f64`; got:\n{rust}"
    );
}

#[test]
fn the_instance_generator_receiver_forms_still_specialize() {
    for (label, source, expected) in [
        (
            "rd76_instance_generator_receiver",
            INSTANCE_GENERATOR_RECEIVER_COALESCE,
            "1.5",
        ),
        (
            "rd76_variable_generator_receiver",
            VARIABLE_GENERATOR_RECEIVER_COALESCE,
            "1.5",
        ),
        (
            "rd76_inherited_generator_receiver",
            INHERITED_GENERATOR_RECEIVER_COALESCE,
            "1.5",
        ),
        (
            "rd76_this_generator_receiver",
            THIS_GENERATOR_RECEIVER_COALESCE,
            "1.5",
        ),
    ] {
        let rust = assert_matches_node(label, source, expected);
        let flat = compact(&rust);
        assert!(
            !flat.contains("asi64"),
            "{label}: the coalesce result must not be truncated; got:\n{rust}"
        );
        assert!(
            !flat.contains("Generator<i64>"),
            "{label}: the outer generator must be specialized at `f64`; got:\n{rust}"
        );
    }
}

#[test]
fn a_reassigned_generator_place_is_refused_before_codegen() {
    for (label, source) in [
        ("rd76_reassigned_declared", GENERATOR_REASSIGNED_DECLARED),
        ("rd76_reassigned_inferred", GENERATOR_REASSIGNED_INFERRED),
        ("rd76_reassigned_generic", GENERATOR_REASSIGNED_GENERIC),
        ("rd76_reassigned_union", GENERATOR_REASSIGNED_UNION),
    ] {
        assert_eq!(
            node_prints(label, source),
            "1.5",
            "{label}: node keeps the second generator and reads 1.5, so refusing the source is a \
             documented divergence"
        );
        let out = assert_refused(label, source, "E0517");
        assert!(
            out.diagnostics
                .iter()
                .any(|diagnostic| diagnostic.message.contains("reassigned")),
            "{label}: the refusal must name the reassignment; got {:?}",
            out.diagnostics
        );
    }
}

#[test]
fn a_generator_stored_in_a_nullable_union_place_matches_node() {
    for (label, source) in [
        ("rd76_union_place", GENERATOR_INTO_A_UNION_PLACE),
        (
            "rd76_union_place_null",
            GENERATOR_INTO_A_NULLABLE_UNION_PLACE,
        ),
        (
            "rd76_union_place_checked",
            GENERATOR_INTO_A_CHECKED_UNION_PLACE,
        ),
    ] {
        let rust = assert_matches_node(label, source, "1.5");
        assert!(
            compact(&rust).contains("Generator<f64>"),
            "{label}: the nullable place must be retyped to the generator's own type, exactly as \
             the head revision emitted it; got:\n{rust}"
        );
    }
}

#[test]
fn a_generator_stored_in_an_erased_primitive_union_is_refused() {
    assert_eq!(
        node_prints(
            "rd76_primitive_union_place_node",
            GENERATOR_INTO_AN_ERASED_PRIMITIVE_UNION_PLACE
        ),
        "0",
        "node erases the annotation and runs the source, so refusing it is a documented divergence"
    );
    let out = assert_refused(
        "rd76_primitive_union_place",
        GENERATOR_INTO_AN_ERASED_PRIMITIVE_UNION_PLACE,
        "E0517",
    );
    assert!(
        out.diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains("declared type")),
        "a `number | string` place has no generator member and erases to `()`, so the value-place \
         check must still refuse it; got {:?}",
        out.diagnostics
    );
}

#[test]
fn a_generator_identity_assignment_statement_is_accepted_and_matches_node() {
    let rust = assert_matches_node(
        "rd76_identity_assignment",
        GENERATOR_IDENTITY_ASSIGNMENT,
        "0",
    );
    assert!(
        !compact(&rust).contains("clone"),
        "an identity assignment statement copies nothing, so the emission must not call `clone`; \
         got:\n{rust}"
    );
}

#[test]
fn a_generator_identity_assignment_expression_is_refused() {
    assert_eq!(
        node_prints(
            "rd76_identity_expression_node",
            GENERATOR_IDENTITY_ASSIGNMENT_EXPRESSION
        ),
        "0",
        "node evaluates the identity assignment to the generator and the function returns 0, so \
         refusing the source is a documented divergence"
    );
    let out = assert_refused(
        "rd76_identity_expression",
        GENERATOR_IDENTITY_ASSIGNMENT_EXPRESSION,
        "E0517",
    );
    assert!(
        out.diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains("no clone")),
        "only the statement form can be dropped; an identity assignment whose value is used still \
         needs the copy that `Generator<T>` cannot provide; got {:?}",
        out.diagnostics
    );
}

#[test]
fn a_generator_copied_into_another_place_is_refused() {
    for (label, source) in [
        ("rd76_declared_copy", GENERATOR_DECLARED_COPY),
        ("rd76_inferred_copy", GENERATOR_INFERRED_COPY),
    ] {
        assert_eq!(
            node_prints(label, source),
            "1.5",
            "{label}: node aliases the same generator and reads 1.5, so refusing the source is a \
             documented divergence"
        );
        let out = assert_refused(label, source, "E0517");
        assert!(
            out.diagnostics
                .iter()
                .any(|diagnostic| diagnostic.message.contains("no clone")),
            "{label}: the refusal must explain that a generator value has no clone; got {:?}",
            out.diagnostics
        );
    }
}

#[test]
fn a_generator_parameter_that_is_used_in_the_body_is_refused() {
    for (label, source, node_expected) in [
        (
            "rd76_iterated_parameter",
            GENERATOR_PARAMETER_ITERATED,
            "1.5",
        ),
        (
            "rd76_used_parameter_never_called",
            GENERATOR_PARAMETER_USED_BUT_NEVER_CALLED,
            "0",
        ),
    ] {
        assert_eq!(
            node_prints(label, source),
            node_expected,
            "{label}: node runs the program, so refusing the source is a documented divergence"
        );
        let out = assert_refused(label, source, "E0401");
        assert!(
            out.diagnostics.iter().any(|diagnostic| {
                diagnostic.message.contains("parameter") && diagnostic.message.contains("no clone")
            }),
            "{label}: the refusal must say that a generator cannot be passed into a function; got \
             {:?}",
            out.diagnostics
        );
    }
}

#[test]
fn a_generator_parameter_that_is_only_passed_still_does_not_compile() {
    for (label, source) in [
        ("rd76_optional_parameter", GENERATOR_OPTIONAL_PARAMETER),
        ("rd76_union_parameter", GENERATOR_UNION_PARAMETER),
    ] {
        assert_eq!(
            node_prints(label, source),
            "0",
            "{label}: node runs the program, so accepting it is a documented divergence"
        );
        let rust = emitted(source);
        let output = run_generated_crate_output(label, &rust, &sync_main(label));
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(
            !output.status.success(),
            "{label}: the annotation is not refused when the parameter is never used in the body, \
             and the emitted parameter type is `()`/`Option<()>`, so the call that passes the \
             generator cannot compile; stdout:\n{}",
            String::from_utf8_lossy(&output.stdout)
        );
        assert!(
            stderr.contains("E0308"),
            "{label}: the accepted emission must fail exactly on the mismatched argument at the \
             call, not on something else; got:\n{stderr}"
        );
    }
}

#[test]
fn an_unused_generator_parameter_annotation_is_accepted_and_matches_node() {
    for (label, source, node_expected) in [
        (
            "rd76_parameter_called_with_undefined",
            GENERATOR_PARAMETER_CALLED_WITH_UNDEFINED,
            "5",
        ),
        (
            "rd76_parameter_never_called",
            GENERATOR_PARAMETER_NEVER_CALLED,
            "0",
        ),
    ] {
        let out = compile(source);
        assert!(
            out.rust_source.is_some(),
            "{label}: a generator-annotated parameter that is never used in the body must be \
             accepted; got {:?}",
            out.diagnostics
        );
        assert!(
            !out.diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code.as_str() == "E0401"),
            "{label}: the annotation alone must not trigger the generator-parameter refusal; got \
             {:?}",
            out.diagnostics
        );
        assert_matches_node(label, source, node_expected);
    }
}

#[test]
fn a_generator_union_with_a_concrete_member_is_accepted_and_matches_node() {
    for (label, source, node_expected) in [
        (
            "rd76_inline_number_union",
            GENERATOR_INTO_AN_INLINE_NUMBER_UNION_PLACE,
            "1.5",
        ),
        (
            "rd76_number_union",
            GENERATOR_INTO_A_NUMBER_UNION_PLACE,
            "0",
        ),
    ] {
        let rust = assert_matches_node(label, source, node_expected);
        assert!(
            compact(&rust).contains("Generator<f64>"),
            "{label}: a union that explicitly names the generator must be retyped to the \
             generator's own type, exactly as the head revision emitted it; got:\n{rust}"
        );
    }
}

#[test]
fn the_union_arm_accepts_one_fitting_member_and_still_refuses_a_memberless_union() {
    for (label, source) in [
        ("rd76_union_with_void", GENERATOR_INTO_A_VOID_UNION_PLACE),
        (
            "rd76_union_with_string",
            GENERATOR_INTO_A_STRING_UNION_PLACE,
        ),
        ("rd76_union_with_class", GENERATOR_INTO_A_CLASS_UNION_PLACE),
    ] {
        let out = compile(source);
        assert!(
            !out.has_errors(),
            "{label}: one tertiary member that does not fit must not veto the generator member; \
             got {:?}",
            out.diagnostics
        );
        let rust = out
            .rust_source
            .expect("an accepted union place must reach the backend");
        assert!(
            compact(&rust).contains("Generator<f64>"),
            "{label}: the accepted union place must be retyped to the generator's own type; got:\n\
             {rust}"
        );
    }
    for (label, source) in [
        (
            "rd76_erased_primitive_undefined_union",
            GENERATOR_INTO_AN_ERASED_PRIMITIVE_UNDEFINED_UNION_PLACE,
        ),
        (
            "rd76_erased_primitive_null_union",
            GENERATOR_INTO_AN_ERASED_PRIMITIVE_NULL_UNION_PLACE,
        ),
    ] {
        assert_refused(label, source, "E0517");
    }
}

#[test]
fn a_generator_union_place_filled_from_a_local_is_refused() {
    assert_eq!(
        node_prints(
            "rd76_union_let_from_a_local_node",
            GENERATOR_UNION_LET_FROM_A_LOCAL
        ),
        "1.5",
        "node aliases the generator and reads 1.5, so refusing the source is a documented divergence"
    );
    let out = assert_refused(
        "rd76_union_let_from_a_local",
        GENERATOR_UNION_LET_FROM_A_LOCAL,
        "E0517",
    );
    assert!(
        out.diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains("no clone")),
        "a nullable place may receive a generator call but not a copy of a generator local; got {:?}",
        out.diagnostics
    );
}

#[test]
fn a_declared_number_array_index_is_accepted_and_documented() {
    let source = DECLARED_NUMBER_ARRAY_INDEX_WITH_A_WIDENED_PLACE;
    let node = node_prints_call("rd76_declared_number_index_node", source, "get()");
    assert_eq!(
        node, "undefined",
        "node reads an absent slot for a fractional index"
    );
    let rust = emitted(source);
    assert!(
        compact(&rust).contains("letmutk:f64=0.0"),
        "the accumulating place must be widened so that the boundary scan visits this function at \
         all; without a widened place the index arm is never consulted and this test cannot fail \
         when the arm is widened back; got:\n{rust}"
    );
    check_generated_crate("rd76_declared_number_index", &rust);
    let main = "use ts_aot_runtime::{Bump, Ctx, Host};\n\nstruct NoHost;\nimpl Host for NoHost {}\n\n\
         fn main() {\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx { arena: &bump, host: &host };\n    \
         println!(\"{}\", rd76_declared_number_index::get(&ctx));\n}\n";
    let output = run_generated_crate_output("rd76_declared_number_index", &rust, main);
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(
        !output.status.success(),
        "the declared-`number` index is not a widened place, so the narrowed `E0518` index arm \
         does not refuse it; the crate compiles and then panics at run time where node returns \
         `undefined`; stdout:\n{}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert!(
        stderr.contains("is not a valid array index"),
        "the run-time failure must be the array-index throw; got:\n{stderr}"
    );
}

#[test]
fn a_widened_key_into_a_record_is_not_refused_as_an_array_index() {
    let node = node_prints("rd76_record_index_node", WIDENED_KEY_INTO_A_RECORD);
    assert_eq!(
        node, "undefined",
        "node reads an absent string key for a numeric index into a record"
    );
    let out = compile(WIDENED_KEY_INTO_A_RECORD);
    assert!(
        !out.has_errors(),
        "the record index must be accepted with no error diagnostic; got {:?}",
        out.diagnostics
    );
    assert!(
        !out.diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code.as_str() == "E0518"),
        "a record key is not an array index, so the narrowed index arm must not refuse it; got {:?}",
        out.diagnostics
    );
    let rust = out
        .rust_source
        .expect("the accepted record index must reach the backend");
    let main = "use ts_aot_runtime::{Bump, Ctx, Host};\n\nstruct NoHost;\nimpl Host for NoHost {}\n\n\
         fn main() {\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx { arena: &bump, host: &host };\n    \
         println!(\"{}\", rd76_record_index::got(&ctx));\n}\n";
    let output = run_generated_crate_output("rd76_record_index", &rust, main);
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(
        !output.status.success(),
        "the pre-existing record-index codegen gap emits `ObjectLit0[n as usize]`, which does not \
         compile; this source is accepted without a diagnostic and cannot build, a divergence from \
         node that this test pins instead of blessing; stdout:\n{}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert!(
        stderr.contains("E0608") && stderr.contains("cannot index"),
        "the accepted emission must fail exactly on the record index, not on something else; got:\n\
         {stderr}"
    );
}
