use std::sync::atomic::{AtomicU64, Ordering};

use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};
use ts_aot_test_support::{run_generated_crate, run_generated_crate_output};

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

fn rust_of(source: &str) -> String {
    let out = compile(source);
    assert!(
        !out.has_errors(),
        "must compile through the full pipeline; got {:?}",
        out.diagnostics
    );
    out.rust_source
        .expect("emit-crate must populate rust_source")
}

fn main_that_prints(package: &str) -> String {
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\n\
         struct NoHost;\n\
         impl Host for NoHost {{}}\n\n\
         fn main() {{\n    \
         let host = NoHost;\n    \
         let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    \
         println!(\"{{}}\", {package}::got(&ctx));\n}}\n"
    )
}

fn run_node(label: &str, source: &str) -> std::process::Output {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_rd50_review_{}_{}_{}",
        std::process::id(),
        label,
        counter
    ));
    std::fs::create_dir_all(&dir).expect("create the node fixture directory");
    let _directory = NodeFixtureDirectory(dir.clone());
    let file = dir.join("fixture.ts");
    std::fs::write(&file, format!("{source}\nconsole.log(String(got()));\n"))
        .expect("write the node fixture");
    std::process::Command::new("node")
        .arg("--experimental-strip-types")
        .arg(&file)
        .output()
        .expect("run node --experimental-strip-types")
}

fn node_prints(label: &str, source: &str) -> String {
    let output = run_node(label, source);
    assert!(
        output.status.success(),
        "{label}: node --experimental-strip-types must run the fixture;\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn run_and_normalize(label: &str, source: &str, expected: &str) {
    assert_eq!(
        node_prints(label, source),
        expected,
        "{label}: `node --experimental-strip-types` v26.13.1 prints {expected} for this source"
    );
    let rust = rust_of(source);
    let stdout = run_generated_crate(label, &rust, &main_that_prints(label));
    let printed = stdout.lines().last().unwrap_or_default().trim().to_owned();
    assert_eq!(
        printed, expected,
        "{label}: the generated crate must print {expected}; got `{printed}` with stdout:\n{stdout}"
    );
}

fn assert_refused_with(label: &str, source: &str, expected_code: &str, node_value: &str) -> String {
    assert_eq!(
        node_prints(label, source),
        node_value,
        "{label}: `node --experimental-strip-types` v26.13.1 prints {node_value} for this source, \
         which this target cannot reproduce, so the source must be refused"
    );
    let out = compile(source);
    let message = out
        .diagnostics
        .errors()
        .find(|diagnostic| diagnostic.code.as_str() == expected_code)
        .map_or_else(
            || {
                panic!(
                    "{label}: the source must be refused with {expected_code}; got {:?}",
                    out.diagnostics
                )
            },
            |diagnostic| diagnostic.message.clone(),
        );
    assert!(
        out.rust_source.is_none(),
        "{label}: a refused source must not emit Rust; got:\n{:?}",
        out.rust_source
    );
    message
}

fn assert_refused(label: &str, source: &str, expected_code: &str) -> String {
    let out = compile(source);
    let message = out
        .diagnostics
        .errors()
        .find(|diagnostic| diagnostic.code.as_str() == expected_code)
        .map_or_else(
            || {
                panic!(
                    "{label}: the source must be refused with {expected_code}; got {:?}",
                    out.diagnostics
                )
            },
            |diagnostic| diagnostic.message.clone(),
        );
    assert!(
        out.rust_source.is_none(),
        "{label}: a refused source must not emit Rust; got:\n{:?}",
        out.rust_source
    );
    message
}

fn assert_aborts_with(label: &str, source: &str, node_value: &str, needle: &str) {
    assert_eq!(
        node_prints(label, source),
        node_value,
        "{label}: `node --experimental-strip-types` v26.13.1 prints {node_value} for this source, \
         which this target cannot reproduce, so the crate must abort instead of answering"
    );
    let rust = rust_of(source);
    let output = run_generated_crate_output(label, &rust, &main_that_prints(label));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success(),
        "{label}: the generated crate must abort; stdout:\n{}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert!(
        stderr.contains(needle),
        "{label}: the abort must report {needle:?}; stderr:\n{stderr}"
    );
}

const CATCH_NUMBER: &str = "export function got(): number { \
     try { throw 7; } catch (e) { return e as number; } }";

const CATCH_NUMBER_ARITHMETIC: &str = "export function got(): number { \
     try { throw 7; } catch (e) { return (e as number) + 1; } }";

const CATCH_TYPED_NUMBER: &str = "export function got(): number { \
     try { throw 7; } catch (e: number) { return e; } }";

const CATCH_TYPED_BOOL: &str = "export function got(): number { \
     try { throw true; } catch (e: boolean) { return e ? 1 : 0; } }";

const CATCH_BOOL_ASSERTION: &str = "export function got(): number { \
     try { throw true; } catch (e) { return (e as boolean) ? 1 : 0; } }";

const CATCH_TYPED_STRING: &str = "export function got(): number { \
     try { throw \"ab\"; } catch (e: string) { return e.length; } }";

const CATCH_TYPEOF: &str = "export function got(): number { \
     try { throw 7; } catch (e) { return typeof e === \"number\" ? 1 : 0; } }";

const CATCH_UNDEFINED: &str = "export function got(): number { \
     try { throw undefined; } catch (e) { return e === undefined ? 1 : 0; } }";

const CATCH_NULL: &str = "export function got(): number { \
     try { throw null; } catch (e) { return e === null ? 1 : 0; } }";

const CATCH_RETHROW: &str = "export function got(): number { \
     try { throw 7; } catch (e) { try { throw e; } catch (f) { return f as number; } } }";

const CATCH_FINALLY: &str = "export function got(): number { \
     try { throw 7; } catch (e) { return e as number; } finally { } }";

const CATCH_NESTED_TRYS: &str = "export function got(): number { \
     try { try { throw \"x\"; } catch (inner) { throw 9; } } \
     catch (outer) { return outer as number; } }";

const CATCH_NUMBER_FOR_STRING: &str = "export function got(): number { \
     try { throw \"x\"; } catch (e) { return e as number; } }";

const CATCH_OBJECT_LITERAL: &str = "export function got(): number { \
     try { throw { code: 3 }; } catch (e) { return 1; } }";

const CATCH_CLASS_INSTANCE: &str = "class E { code: number = 3; } export function got(): number { \
     try { throw new E(); } catch (e: E) { return e.code; } }";

#[test]
fn an_untyped_catch_binding_asserted_to_number_keeps_the_thrown_number() {
    run_and_normalize("rd50_catch_number", CATCH_NUMBER, "7");
    run_and_normalize("rd50_catch_number_arithmetic", CATCH_NUMBER_ARITHMETIC, "8");
}

#[test]
fn a_typed_catch_binding_recovers_an_integer_payload() {
    run_and_normalize("rd50_catch_typed_number", CATCH_TYPED_NUMBER, "7");
}

#[test]
fn a_catch_binding_keeps_the_thrown_boolean_kind() {
    run_and_normalize("rd50_catch_typed_bool", CATCH_TYPED_BOOL, "1");
    run_and_normalize("rd50_catch_bool_assertion", CATCH_BOOL_ASSERTION, "1");
}

#[test]
fn a_catch_binding_keeps_the_thrown_string_kind() {
    run_and_normalize("rd50_catch_typed_string", CATCH_TYPED_STRING, "2");
}

#[test]
fn typeof_on_an_untyped_catch_binding_reports_the_thrown_kind() {
    run_and_normalize("rd50_catch_typeof", CATCH_TYPEOF, "1");
}

#[test]
fn throwing_a_nullish_value_keeps_the_nullish_kind() {
    run_and_normalize("rd50_catch_undefined", CATCH_UNDEFINED, "1");
    run_and_normalize("rd50_catch_null", CATCH_NULL, "1");
}

#[test]
fn a_rethrown_and_a_nested_throw_reach_the_outer_catch() {
    run_and_normalize("rd50_catch_rethrow", CATCH_RETHROW, "7");
    run_and_normalize("rd50_catch_nested_trys", CATCH_NESTED_TRYS, "9");
}

#[test]
fn finally_does_not_disturb_the_catch_binding() {
    run_and_normalize("rd50_catch_finally", CATCH_FINALLY, "7");
}

#[test]
fn a_payload_of_a_different_primitive_kind_cannot_be_used_as_the_asserted_type() {
    assert_aborts_with(
        "rd50_catch_number_for_string",
        CATCH_NUMBER_FOR_STRING,
        "x",
        "TypeError",
    );
}

#[test]
fn throwing_an_object_or_a_class_instance_is_refused() {
    let message = assert_refused_with(
        "rd50_catch_object_literal",
        CATCH_OBJECT_LITERAL,
        "E0300",
        "1",
    );
    assert!(
        message.contains("cannot cross the `'static` panic boundary"),
        "the refusal must explain the panic-payload boundary; got: {message}"
    );
    let message = assert_refused_with(
        "rd50_catch_class_instance",
        CATCH_CLASS_INSTANCE,
        "E0300",
        "3",
    );
    assert!(
        message.contains("cannot cross the `'static` panic boundary"),
        "the refusal must explain the panic-payload boundary; got: {message}"
    );
}

const UPCAST_BASE_FIELD: &str = "class C { x: number = 1; m(): number { return this.x; } } \
     class D extends C { y: number = 2; } \
     export function got(): number { const d: C = new D(); \
     return d.x + (d instanceof D ? 1 : 0); }";

const UPCAST_OVERRIDE: &str = "class C { x: number = 1; m(): number { return this.x; } } \
     class D extends C { m(): number { return this.x + 10; } } \
     export function got(): number { const d: C = new D(); return d.m(); }";

const UPCAST_THREE_LEVELS: &str = "class C { x: number = 1; } class D extends C { y: number = 2; } \
     class E extends D { z: number = 3; } \
     export function got(): number { const e: C = new E(); \
     return e.x + (e instanceof E ? 1 : 0); }";

const UPCAST_FIELD_WRITE: &str = "class C { x: number = 1; } class D extends C { y: number = 2; } \
     export function got(): number { const d: C = new D(); d.x = 5; return d.x; }";

const UPCAST_BASE_CHECK: &str = "class C { x: number = 1; } class D extends C { y: number = 2; } \
     export function got(): number { const d = new D(); return d instanceof C ? 1 : 0; }";

const UPCAST_SIDE_EFFECT: &str = "let calls = 0; class C { x: number = 1; } \
     function make(): C { calls = calls + 1; return new C(); } \
     export function got(): number { \
     const hit = make() instanceof C ? 1 : 0; return calls * 10 + hit; }";

const UPCAST_BACK_TO_D: &str = "class C { x: number = 1; } class D extends C { y: number = 2; } \
     export function got(): number { const d: C = new D(); const e: D = d; return e.y; }";

const UPCAST_ARRAY: &str = "class C { x: number = 1; } class D extends C { y: number = 2; } \
     export function got(): number { const a: C[] = [new D(), new D()]; return a[0].x; }";

const UPCAST_PARAMETER: &str = "class C { x: number = 1; } class D extends C { y: number = 2; } \
     function f(c: C): number { return c.x; } \
     export function got(): number { return f(new D()); }";

const UPCAST_REASSIGNED: &str = "class C { x: number = 1; } class D extends C { y: number = 2; } \
     export function got(): number { let d: C = new D(); d = new C(); return d.x; }";

#[test]
fn an_upcast_binding_reads_base_fields_and_keeps_the_dynamic_class() {
    run_and_normalize("rd50_upcast_base_field", UPCAST_BASE_FIELD, "2");
    run_and_normalize("rd50_upcast_three_levels", UPCAST_THREE_LEVELS, "2");
    run_and_normalize("rd50_upcast_field_write", UPCAST_FIELD_WRITE, "5");
}

#[test]
fn a_base_typed_method_call_dispatches_to_the_override() {
    run_and_normalize("rd50_upcast_override", UPCAST_OVERRIDE, "11");
}

#[test]
fn instanceof_still_sees_the_base_class_and_keeps_the_receiver_side_effect() {
    run_and_normalize("rd50_upcast_base_check", UPCAST_BASE_CHECK, "1");
    run_and_normalize("rd50_upcast_side_effect", UPCAST_SIDE_EFFECT, "11");
}

#[test]
fn an_upcast_binding_cannot_flow_into_a_derived_or_base_slot() {
    let message = assert_refused_with("rd50_upcast_back_to_d", UPCAST_BACK_TO_D, "E0515", "2");
    assert!(
        message.contains("declared with a base class"),
        "the refusal must name the base-typed binding; got: {message}"
    );
    let message = assert_refused_with("rd50_upcast_array", UPCAST_ARRAY, "E0515", "1");
    assert!(
        message.contains("flows into a place declared as class"),
        "the refusal must name the slot; got: {message}"
    );
    assert_refused_with("rd50_upcast_parameter", UPCAST_PARAMETER, "E0515", "1");
    assert_refused_with("rd50_upcast_reassigned", UPCAST_REASSIGNED, "E0515", "1");
}

const DELETE_OPTIONAL_CLASS_FIELD: &str = "class C { x?: number = 1; } \
     export function got(): number { const c = new C(); \
     const before = c.x === undefined ? 1 : 0; delete c.x; \
     const after = c.x === undefined ? 10 : 0; return before + after; }";

const DELETE_OPTIONAL_CHAIN_FIELD: &str = "class C { x?: number = 1; } \
     export function got(): number { const c = new C(); delete c?.x; \
     return c.x === undefined ? 7 : 0; }";

const DELETE_UNION_FIELD: &str = "class C { x: number | undefined = 1; } \
     export function got(): number { const c = new C(); delete c.x; \
     return c.x === undefined ? 7 : 0; }";

const DELETE_OBJECT_LITERAL_FIELD: &str = "export function got(): number { \
     const c = { x: 1 as number | undefined }; delete c.x; \
     return c.x === undefined ? 7 : 0; }";

const DELETE_NULLISH_RECEIVER: &str = "class C { x?: number = 1; } \
     export function got(): number { const c: C | undefined = undefined; \
     return delete c?.x ? 7 : 0; }";

const DELETE_NESTED_CHAIN: &str = "class B { b?: number = 1; } class A { a?: B = new B(); } \
     export function got(): number { const c = new A(); delete c?.a?.b; \
     return c.a?.b === undefined ? 7 : 0; }";

const DELETE_RECEIVER_ONCE: &str = "let calls = 0; class C { x?: number = 1; } \
     function make(): C { calls = calls + 1; return new C(); } \
     export function got(): number { delete make()?.x; return calls; }";

const DELETE_NON_OPTIONAL: &str = "class C { x: number = 1; } \
     export function got(): number { const c = new C(); delete c.x; return 0; }";

const DELETE_ARRAY_ELEMENT: &str = "export function got(): number { \
     const a: number[] = [1, 2]; delete a[0]; return 0; }";

const DELETE_BINDING: &str = "export function got(): number { let x = 1; delete x; return 0; }";

const DELETE_COMPUTED_KEY: &str = "export function got(): number { \
     const c = { x: 1 as number | undefined }; const k = \"x\"; delete c[k]; return 0; }";

#[test]
fn deleting_an_optional_class_field_makes_it_absent() {
    run_and_normalize(
        "rd50_delete_optional_class_field",
        DELETE_OPTIONAL_CLASS_FIELD,
        "10",
    );
    run_and_normalize(
        "rd50_delete_optional_chain_field",
        DELETE_OPTIONAL_CHAIN_FIELD,
        "7",
    );
    run_and_normalize("rd50_delete_union_field", DELETE_UNION_FIELD, "7");
}

#[test]
fn deleting_an_optional_object_literal_field_makes_it_absent() {
    run_and_normalize(
        "rd50_delete_object_literal_field",
        DELETE_OBJECT_LITERAL_FIELD,
        "7",
    );
}

#[test]
fn a_nullish_receiver_answers_true_without_touching_anything() {
    run_and_normalize("rd50_delete_nullish_receiver", DELETE_NULLISH_RECEIVER, "7");
}

#[test]
fn deleting_a_nested_optional_chain_makes_the_inner_field_absent() {
    run_and_normalize("rd50_delete_nested_chain", DELETE_NESTED_CHAIN, "7");
}

#[test]
fn delete_evaluates_its_receiver_exactly_once() {
    run_and_normalize("rd50_delete_receiver_once", DELETE_RECEIVER_ONCE, "1");
}

#[test]
fn delete_of_a_non_optional_place_is_refused() {
    let message = assert_refused_with(
        "rd50_delete_non_optional",
        DELETE_NON_OPTIONAL,
        "E0423",
        "0",
    );
    assert!(
        message.contains("every declared field"),
        "the refusal must explain that a struct always owns its fields; got: {message}"
    );
    let message = assert_refused_with(
        "rd50_delete_array_element",
        DELETE_ARRAY_ELEMENT,
        "E0423",
        "0",
    );
    assert!(
        message.contains("dense vector that cannot hold a hole"),
        "the refusal must explain the hole policy; got: {message}"
    );
    assert_refused("rd50_delete_binding", DELETE_BINDING, "E0423");
    assert_refused_with(
        "rd50_delete_computed_key",
        DELETE_COMPUTED_KEY,
        "E0423",
        "0",
    );
}
