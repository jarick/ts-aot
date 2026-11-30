use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};
use ts_aot_test_support::{check_generated_crate, run_generated_crate};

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

fn rust_of(source: &str) -> String {
    let out = compile(source);
    assert!(
        !out.has_errors(),
        "must compile through the full pipeline; got {:?}",
        out.diagnostics
    );
    out.rust_source
        .expect("emit-rust must populate rust_source")
}

fn main_asserting(package: &str, expected: &str) -> String {
    format!(
        r#"
use ts_aot_runtime::{{Bump, Ctx, Host}};

struct NoHost;
impl Host for NoHost {{}}

fn main() {{
    let host = NoHost;
    let bump = Bump::new();
    let ctx = Ctx {{ arena: &bump, host: &host }};
    assert_eq!({package}::got(&ctx), {expected});
    println!("ok");
}}
"#
    )
}

fn runs_to(package: &str, source: &str, expected: &str) {
    let rust = rust_of(source);
    check_generated_crate(package, &rust);
    let stdout = run_generated_crate(package, &rust, &main_asserting(package, expected));
    assert!(stdout.contains("ok"), "got stdout:\n{stdout}");
}

fn runs_to_none(package: &str, source: &str) {
    let rust = rust_of(source);
    check_generated_crate(package, &rust);
    let main = format!(
        r#"
use ts_aot_runtime::{{Bump, Ctx, Host}};

struct NoHost;
impl Host for NoHost {{}}

fn main() {{
    let host = NoHost;
    let bump = Bump::new();
    let ctx = Ctx {{ arena: &bump, host: &host }};
    assert!({package}::got(&ctx).is_none());
    println!("ok");
}}
"#
    );
    let stdout = run_generated_crate(package, &rust, &main);
    assert!(stdout.contains("ok"), "got stdout:\n{stdout}");
}

fn refused_with(source: &str, code: &str) {
    let out = compile(source);
    assert!(
        out.has_errors(),
        "the mismatch must be refused; got {:?}",
        out.diagnostics
    );
    assert!(
        out.diagnostics.errors().any(|d| d.code.as_str() == code),
        "expected a {code} refusal; got {:?}",
        out.diagnostics
    );
    assert!(
        out.rust_source.is_none(),
        "no Rust may be emitted for a refused program; got:\n{:?}",
        out.rust_source
    );
}

#[test]
fn a_number_field_with_an_unannotated_arrow_builds_and_returns_the_node_value() {
    const SOURCE: &str = "class A { f: () => number = () => 5; } \
         export function got(): number { const a = new A(); return a.f(); }";
    runs_to("fx_cty_field_number", SOURCE, "5.0");
}

#[test]
fn a_number_field_with_an_integral_float_literal_builds_and_returns_the_node_value() {
    const SOURCE: &str = "class A { f: () => number = () => 5.0; } \
         export function got(): number { const a = new A(); return a.f(); }";
    runs_to("fx_cty_field_float", SOURCE, "5.0");
}

#[test]
fn a_string_field_with_an_unannotated_arrow_builds_and_returns_the_node_value() {
    const SOURCE: &str = "class A { f: () => string = () => \"x\"; } \
         export function got(): string { const a = new A(); return a.f(); }";
    runs_to(
        "fx_cty_field_string",
        SOURCE,
        "ts_aot_runtime::JsString::from(\"x\")",
    );
}

#[test]
fn a_boolean_field_with_an_unannotated_arrow_builds_and_returns_the_node_value() {
    const SOURCE: &str = "class A { f: () => boolean = () => true; } \
         export function got(): boolean { const a = new A(); return a.f(); }";
    runs_to("fx_cty_field_boolean", SOURCE, "true");
}

#[test]
fn a_void_field_with_an_unannotated_arrow_builds_and_discards_the_returned_value() {
    const SOURCE: &str = "class A { f: () => void = () => 5; n: number = 7; } \
         export function got(): number { const a = new A(); a.f(); return a.n; }";
    runs_to("fx_cty_field_void", SOURCE, "7.0");
}

#[test]
fn a_void_field_with_an_annotated_arrow_that_returns_a_value_builds_and_discards_it() {
    const SOURCE: &str = "class A { f: () => void = (): void => 5; n: number = 7; } \
         export function got(): number { const a = new A(); a.f(); return a.n; }";
    runs_to("fx_cty_field_void_annotated", SOURCE, "7.0");
}

#[test]
fn a_class_instance_field_with_an_unannotated_arrow_builds_and_returns_the_node_value() {
    const SOURCE: &str = "class B { a: number = 3; } class A { f: () => B = () => new B(); } \
         export function got(): number { const a = new A(); return a.f().a; }";
    runs_to("fx_cty_field_object", SOURCE, "3.0");
}

#[test]
fn an_array_field_with_an_unannotated_arrow_builds_and_returns_the_node_value() {
    const SOURCE: &str = "class A { f: () => number[] = () => [1, 2]; } \
         export function got(): number { const a = new A(); return a.f()[1]; }";
    runs_to("fx_cty_field_array", SOURCE, "2.0");
}

#[test]
fn an_empty_array_field_with_an_unannotated_arrow_builds_and_returns_the_node_value() {
    const SOURCE: &str = "class A { f: () => number[] = () => []; } \
         export function got(): number { const a = new A(); return a.f().length; }";
    runs_to("fx_cty_field_array_empty", SOURCE, "0.0");
}

#[test]
fn a_number_argument_with_an_unannotated_arrow_builds_and_returns_the_node_value() {
    const SOURCE: &str = "function apply(g: () => number): number { return g(); } \
         export function got(): number { return apply(() => 5); }";
    runs_to("fx_cty_arg_number", SOURCE, "5.0");
}

#[test]
fn a_string_argument_with_an_unannotated_arrow_builds_and_returns_the_node_value() {
    const SOURCE: &str = "function apply(g: () => string): string { return g(); } \
         export function got(): string { return apply(() => \"x\"); }";
    runs_to(
        "fx_cty_arg_string",
        SOURCE,
        "ts_aot_runtime::JsString::from(\"x\")",
    );
}

#[test]
fn a_boolean_argument_with_an_unannotated_arrow_builds_and_returns_the_node_value() {
    const SOURCE: &str = "function apply(g: () => boolean): boolean { return g(); } \
         export function got(): boolean { return apply(() => true); }";
    runs_to("fx_cty_arg_boolean", SOURCE, "true");
}

#[test]
fn a_void_argument_with_an_unannotated_arrow_builds_and_discards_the_returned_value() {
    const SOURCE: &str = "function apply(g: () => void): number { g(); return 1; } \
         export function got(): number { return apply(() => 5); }";
    runs_to("fx_cty_arg_void", SOURCE, "1.0");
}

#[test]
fn a_class_instance_argument_with_an_unannotated_arrow_builds_and_returns_the_node_value() {
    const SOURCE: &str = "class B { a: number = 3; } \
         function apply(g: () => B): number { return g().a; } \
         export function got(): number { return apply(() => new B()); }";
    runs_to("fx_cty_arg_object", SOURCE, "3.0");
}

#[test]
fn an_array_argument_with_an_unannotated_arrow_builds_and_returns_the_node_value() {
    const SOURCE: &str = "function apply(g: () => number[]): number { return g()[1]; } \
         export function got(): number { return apply(() => [1, 2]); }";
    runs_to("fx_cty_arg_array", SOURCE, "2.0");
}

#[test]
fn a_nested_function_type_field_builds_and_returns_the_node_value() {
    const SOURCE: &str = "class A { f: () => () => number = () => () => 5; } \
         export function got(): number { const a = new A(); return a.f()(); }";
    runs_to("fx_cty_nested", SOURCE, "5.0");
}

#[test]
fn a_function_value_stored_in_a_local_and_passed_on_builds_and_returns_the_node_value() {
    const SOURCE: &str = "function apply(g: () => number): number { return g(); } \
         export function got(): number { const g: () => number = () => 5; return apply(g); }";
    runs_to("fx_cty_local_pass", SOURCE, "5.0");
}

#[test]
fn a_function_value_stored_in_a_local_and_called_builds_and_returns_the_node_value() {
    const SOURCE: &str =
        "export function got(): number { const g: () => number = () => 5; return g(); }";
    runs_to("fx_cty_local_call", SOURCE, "5.0");
}

#[test]
fn a_class_method_parameter_with_an_unannotated_arrow_builds_and_returns_the_node_value() {
    const SOURCE: &str = "class A { m(g: () => number): number { return g(); } } \
         export function got(): number { const a = new A(); return a.m(() => 5); }";
    runs_to("fx_cty_method_param", SOURCE, "5.0");
}

#[test]
fn a_function_value_in_an_array_element_builds_and_returns_the_node_value() {
    const SOURCE: &str = "export function got(): number { \
         const xs: (() => number)[] = [() => 5]; return xs[0](); }";
    runs_to("fx_cty_array_elem", SOURCE, "5.0");
}

#[test]
fn a_function_value_returned_from_a_function_builds_and_returns_the_node_value() {
    const SOURCE: &str = "export function mk(): () => number { return () => 5; } \
         export function got(): number { return mk()(); }";
    runs_to("fx_cty_return_pos", SOURCE, "5.0");
}

#[test]
fn an_annotated_closure_whose_return_type_disagrees_with_the_declared_type_is_refused() {
    const SOURCE: &str = "export function got(): number { \
         const g: () => number = (): string => \"x\"; return g(); }";
    refused_with(SOURCE, "E0422");
}

#[test]
fn a_function_reference_with_a_different_return_type_is_refused_at_a_call_argument() {
    const SOURCE: &str = "function h(): i64 { return 5; } \
         function apply(g: () => number): number { return g(); } \
         export function got(): number { return apply(h); }";
    refused_with(SOURCE, "E0422");
}

#[test]
fn a_function_reference_with_a_different_return_type_is_refused_in_an_array_element() {
    const SOURCE: &str = "function h(): i64 { return 5; } \
         export function got(): number { const xs: (() => number)[] = [h]; return xs[0](); }";
    refused_with(SOURCE, "E0422");
}

#[test]
fn a_function_reference_with_a_different_return_type_is_refused_at_a_return() {
    const SOURCE: &str = "function h(): i64 { return 5; } \
         export function mk(): () => number { return h; }";
    refused_with(SOURCE, "E0422");
}

#[test]
fn an_object_literal_return_in_a_declared_function_type_is_refused() {
    const SOURCE: &str = "class A { f: () => { a: number } = () => ({ a: 1 }); } \
         export function got(): number { const a = new A(); return a.f().a; }";
    let out = compile(SOURCE);
    assert!(
        out.has_errors(),
        "an object literal returned from a closure is not representable and must be refused; \
         got {:?}",
        out.diagnostics
    );
    assert!(
        out.rust_source.is_none(),
        "no Rust may be emitted for a refused program; got:\n{:?}",
        out.rust_source
    );
}

#[test]
fn an_object_literal_returned_from_a_local_arrow_is_refused_before_emitting_rust() {
    const SOURCE: &str = "export function got(): number { \
         const g: () => number = () => ({ a: 1 }); return g(); }";
    refused_with(SOURCE, "E0422");
}

#[test]
fn an_object_literal_returned_from_an_arrow_at_a_return_is_refused_before_emitting_rust() {
    const SOURCE: &str = "export function mk(): () => number { return () => ({ a: 1 }); } \
         export function got(): number { return mk()(); }";
    refused_with(SOURCE, "E0422");
}

#[test]
fn an_object_literal_returned_from_an_arrow_argument_is_refused_before_emitting_rust() {
    const SOURCE: &str = "function apply(g: () => number): number { return g(); } \
         export function got(): number { return apply(() => ({ a: 1 })); }";
    refused_with(SOURCE, "E0422");
}

#[test]
fn an_object_literal_returned_from_a_function_typed_field_arrow_is_refused_before_emitting() {
    const SOURCE: &str = "class A { f: () => number = () => ({ a: 1 }); } \
         export function got(): number { const a = new A(); return a.f(); }";
    refused_with(SOURCE, "E0422");
}

#[test]
fn an_object_literal_returned_from_an_arrow_in_a_promise_slot_is_refused() {
    const SOURCE: &str = "export function got(): Promise<number> { \
         const g: () => Promise<number> = () => ({ a: 1 }); return g(); }";
    refused_with(SOURCE, "E0422");
}

#[test]
fn a_void_returning_field_arrow_in_an_undefined_slot_runs_to_undefined() {
    const SOURCE: &str = "class A { f: () => number | undefined = () => undefined; } \
         export function got(): number | undefined { const a = new A(); return a.f(); }";
    runs_to_none("fx_cty_field_undefined", SOURCE);
}

#[test]
fn a_void_returning_local_arrow_in_an_undefined_slot_runs_to_undefined() {
    const SOURCE: &str = "export function got(): number | undefined { \
         const g: () => number | undefined = () => undefined; return g(); }";
    runs_to_none("fx_cty_local_undefined", SOURCE);
}

#[test]
fn a_void_returning_arrow_argument_in_an_undefined_slot_runs_to_undefined() {
    const SOURCE: &str = "function apply(g: () => number | undefined): number | undefined { \
         return g(); } \
         export function got(): number | undefined { return apply(() => undefined); }";
    runs_to_none("fx_cty_arg_undefined", SOURCE);
}

#[test]
fn a_void_returning_arrow_at_a_return_in_an_undefined_slot_runs_to_undefined() {
    const SOURCE: &str = "export function mk(): () => number | undefined { \
         return () => undefined; } \
         export function got(): number | undefined { return mk()(); }";
    runs_to_none("fx_cty_return_undefined", SOURCE);
}

#[test]
fn an_empty_arrow_body_in_an_undefined_slot_runs_to_undefined() {
    const SOURCE: &str = "export function got(): number | undefined { \
         const g: () => number | undefined = () => { }; return g(); }";
    runs_to_none("fx_cty_empty_undefined", SOURCE);
}

#[test]
fn a_bare_return_arrow_in_an_undefined_slot_runs_to_undefined() {
    const SOURCE: &str = "export function got(): number | undefined { \
         const g: () => number | undefined = () => { return; }; return g(); }";
    runs_to_none("fx_cty_bare_return_undefined", SOURCE);
}

#[test]
fn a_null_returning_field_arrow_in_a_null_slot_runs_to_null() {
    const SOURCE: &str = "class A { f: () => number | null = () => null; } \
         export function got(): number | null { const a = new A(); return a.f(); }";
    runs_to_none("fx_cty_field_null", SOURCE);
}

#[test]
fn a_null_returning_arrow_in_a_slot_that_only_allows_undefined_is_refused() {
    const SOURCE: &str = "export function got(): number | undefined { \
         const g: () => number | undefined = () => null; return g(); }";
    refused_with(SOURCE, "E0422");
}

#[test]
fn a_void_returning_arrow_in_a_slot_that_only_allows_null_is_refused() {
    const SOURCE: &str = "export function got(): number | null { \
         const g: () => number | null = () => undefined; return g(); }";
    refused_with(SOURCE, "E0422");
}
