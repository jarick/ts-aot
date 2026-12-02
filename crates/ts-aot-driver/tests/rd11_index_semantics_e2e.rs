use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};
use ts_aot_test_support::{run_generated_crate, run_generated_crate_output};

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

fn refused(source: &str, code: &str) -> String {
    let out = compile(source);
    assert!(
        out.has_errors(),
        "`{source}` must be refused; got no errors"
    );
    let messages: Vec<String> = out
        .diagnostics
        .iter()
        .filter(|diag| diag.code.as_str() == code)
        .map(|diag| diag.message.clone())
        .collect();
    assert!(
        !messages.is_empty(),
        "`{source}` must be refused with {code}; got {:?}",
        out.diagnostics
    );
    assert!(
        out.rust_source.is_none(),
        "a refused program must not emit Rust; got:\n{:?}",
        out.rust_source
    );
    messages.join("\n")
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

fn main_that_prints(package: &str) -> String {
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\n\
         struct NoHost;\n\
         impl Host for NoHost {{}}\n\n\
         fn main() {{\n    \
         let host = NoHost;\n    \
         let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    \
         {package}::__ts_aot_dispatch_ts_aot_tla_main(&ctx, &[]);\n    \
         println!(\"{{}}\", {package}::got(&ctx));\n}}\n"
    )
}

fn run_ok(package: &str, source: &str, expected: &str) {
    let rust = rust_of(source);
    let stdout = run_generated_crate(package, &rust, &main_that_prints(package));
    let printed = stdout.lines().last().unwrap_or_default().trim().to_owned();
    assert_eq!(
        printed, expected,
        "`node --experimental-strip-types` prints {expected} for this source, so the generated \
         crate must print {expected}; got `{printed}` with stdout:\n{stdout}"
    );
}

fn run_throws(package: &str, source: &str, needle: &str) {
    let rust = rust_of(source);
    let output = run_generated_crate_output(package, &rust, &main_that_prints(package));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success(),
        "the generated crate must abort instead of writing a wrong slot; stderr:\n{stderr}"
    );
    assert!(
        stderr.contains(needle),
        "the generated crate must report {needle:?}; stderr:\n{stderr}"
    );
}

const DELETE_ARRAY_ELEMENT: &str = "const a: number[] = [1, 2, 3]; delete a[0]; \
     export function got(): number { return a.length; }";

const DELETE_OBJECT_PROPERTY: &str = "type P = { x: number; y: number }; \
     const o: P = { x: 1, y: 2 }; delete o.x; \
     export function got(): number { return Object.keys(o).length; }";

const DELETE_BINDING: &str = "export function got(): number { let x = 1; delete x; return x; }";

const FRACTIONAL_INDEX_WRITE: &str = "const g: number[] = [1, 2, 3]; g[1.5] = 5; \
     export function got(): number { return g.length; }";

const FRACTIONAL_INDEX_READ: &str = "const g: number[] = [1, 2, 3]; \
     export function got(): number { return g[1.5] ?? -1; }";

const CANONICAL_STRING_INDEX: &str = "const g: number[] = [1, 2, 3]; g[\"0\"] = 5; \
     export function got(): number { return g[\"0\"] * 100 + g.length; }";

const NEGATIVE_ZERO_INDEX: &str = "const g: number[] = [7, 1, 2]; g[-0] = 9; \
     export function got(): number { return g[0] * 100 + g.length; }";

const DYNAMIC_FRACTIONAL_WRITE: &str = "const g: number[] = [1, 2, 3]; \
     export function got(): number { const k: number = 1.5; g[k] = 9; return g.length; }";

const DYNAMIC_FRACTIONAL_READ: &str = "const g: (number | undefined)[] = [1, 2, 3]; \
     export function got(): number { const k: number = 1.5; const v = g[k]; \
     if (v === undefined) { return -1; } return v * 100 + g.length; }";

const DYNAMIC_INTEGRAL_READ: &str = "const g: number[] = [1, 2, 3]; \
     export function got(): number { return pick(1); } \
     function pick(i: number): number { return g[i]; }";

const HUGE_LITERAL_INDEX_WRITE: &str = "const g: number[] = [1, 2, 3]; g[2147483648] = 5; \
     export function got(): number { return g.length; }";

const NEW_ARRAY_WITH_LENGTH: &str = "const a: (number | undefined)[] = new Array(3); \
     export function got(): number { return a.length; }";

const ARRAY_FROM_LENGTH: &str = "const a: (number | undefined)[] = Array.from({ length: 3 }); \
     export function got(): number { return a.length; }";

const IN_DENSE_GLOBAL: &str = "const g: number[] = [1, 2, 3]; \
     export function got(): number { return (0 in g ? 1 : 0) * 100 + (5 in g ? 10 : 0) \
     + (2 in g ? 1000 : 0); }";

const IN_LOCAL_DENSE: &str = "const g: number[] = [1, 2, 3]; \
     export function got(): number { const a: number[] = [1, 2, 3]; \
     return (0 in a ? 1 : 0) * 100 + (3 in a ? 10 : 0); }";

const IN_AFTER_PUSH: &str = "const g: number[] = [1, 2, 3]; g.push(4); \
     export function got(): number { return (3 in g ? 1 : 0) * 100 + (4 in g ? 10 : 0); }";

const IN_LENGTH: &str = "const g: number[] = [1, 2, 3]; \
     export function got(): number { return (\"length\" in g ? 1 : 0) * 100; }";

const IN_DYNAMIC_KEY: &str = "const g: number[] = [1, 2, 3]; \
     export function got(): number { const k: number = 1; \
     return (k in g ? 1 : 0) * 100 + (k + 10 in g ? 10 : 0); }";

const IN_NON_INDEX_STRING_KEY: &str = "const g: number[] = [1, 2, 3]; \
     export function got(): number { return \"x\" in g ? 1 : 0; }";

const IN_STRUCT: &str = "type P = { x?: number; y: number }; const o: P = { x: 1, y: 2 }; \
     export function got(): number { return \"x\" in o ? 1 : 0; }";

const OPTIONAL_CHAIN_FRACTIONAL_INDEX: &str = "const g: number[] = [1, 2, 3]; \
     export function got(): number { return at(g, 1.5) ?? -1; } \
     function at(a: number[] | undefined, i: number): number | undefined { return a?.[i]; }";

#[test]
fn deleting_an_array_element_is_refused_with_a_diagnostic() {
    let message = refused(DELETE_ARRAY_ELEMENT, "E0423");
    assert!(
        message.contains("dense vector that cannot hold a hole"),
        "the refusal must explain the hole policy; got: {message}"
    );
}

#[test]
fn deleting_an_object_property_is_refused_with_a_diagnostic() {
    let message = refused(DELETE_OBJECT_PROPERTY, "E0423");
    assert!(
        message.contains("every declared field"),
        "the refusal must explain that a struct always owns its fields; got: {message}"
    );
}

#[test]
fn deleting_a_binding_is_refused_with_a_diagnostic() {
    refused(DELETE_BINDING, "E0423");
}

#[test]
fn a_fractional_index_write_is_refused() {
    let message = refused(FRACTIONAL_INDEX_WRITE, "E0424");
    assert!(
        message.contains("1.5"),
        "the refusal must name the offending key; got: {message}"
    );
}

#[test]
fn a_fractional_index_read_is_refused() {
    refused(FRACTIONAL_INDEX_READ, "E0424");
}

#[test]
fn non_index_keys_on_an_array_are_refused() {
    for key in [
        "NaN",
        "Infinity",
        "undefined",
        "null",
        "true",
        "\"x\"",
        "4294967296",
        "9007199254740992",
    ] {
        let source = format!(
            "const g: number[] = [1, 2, 3]; g[{key}] = 5; \
             export function got(): number {{ return g.length; }}"
        );
        refused(&source, "E0424");
    }
}

#[test]
fn a_canonical_numeric_string_key_writes_and_reads_the_index() {
    run_ok("rd11_canonical_string_index", CANONICAL_STRING_INDEX, "503");
}

#[test]
fn a_non_canonical_string_key_is_refused() {
    refused(
        "const g: number[] = [1, 2, 3]; g[\"01\"] = 5; \
         export function got(): number { return g.length; }",
        "E0424",
    );
}

#[test]
fn negative_zero_indexes_zero() {
    run_ok("rd11_negative_zero", NEGATIVE_ZERO_INDEX, "903");
}

#[test]
fn a_dynamic_fractional_index_write_is_refused_at_runtime() {
    run_throws(
        "rd11_dynamic_fractional_write",
        DYNAMIC_FRACTIONAL_WRITE,
        "is not a valid array index",
    );
}

#[test]
fn a_dynamic_fractional_index_read_reads_absent_like_node() {
    run_ok(
        "rd11_dynamic_fractional_read",
        DYNAMIC_FRACTIONAL_READ,
        "-1",
    );
}

#[test]
fn a_dynamic_integral_index_still_indexes() {
    run_ok("rd11_dynamic_integral_read", DYNAMIC_INTEGRAL_READ, "2");
}

#[test]
fn a_literal_index_beyond_the_dense_cap_is_refused_at_runtime() {
    run_throws(
        "rd11_huge_literal_index",
        HUGE_LITERAL_INDEX_WRITE,
        "cannot assign index 2147483648",
    );
}

#[test]
fn new_array_with_a_length_is_refused() {
    let message = refused(NEW_ARRAY_WITH_LENGTH, "E0425");
    assert!(
        message.contains("creates n holes"),
        "the refusal must explain the hole policy; got: {message}"
    );
}

#[test]
fn array_from_a_length_is_refused() {
    let message = refused(ARRAY_FROM_LENGTH, "P0027");
    assert!(
        message.contains("unknown"),
        "the refusal must explain the unknown element type; got: {message}"
    );
}

#[test]
fn in_on_a_dense_global_array_matches_node() {
    run_ok("rd11_in_dense_global", IN_DENSE_GLOBAL, "1100");
}

#[test]
fn in_on_a_dense_local_array_matches_node() {
    run_ok("rd11_in_dense_local", IN_LOCAL_DENSE, "100");
}

#[test]
fn in_after_push_matches_node() {
    run_ok("rd11_in_after_push", IN_AFTER_PUSH, "100");
}

#[test]
fn length_in_an_array_is_true() {
    run_ok("rd11_in_length", IN_LENGTH, "100");
}

#[test]
fn in_with_a_dynamic_numeric_key_matches_node() {
    run_ok("rd11_in_dynamic_key", IN_DYNAMIC_KEY, "100");
}

#[test]
fn a_non_index_string_key_in_an_array_is_false_like_node() {
    run_ok("rd11_in_non_index_string", IN_NON_INDEX_STRING_KEY, "0");
}

#[test]
fn in_on_a_struct_is_refused() {
    let message = refused(IN_STRUCT, "E0426");
    assert!(
        message.contains("prototype chain"),
        "the refusal must explain the prototype gap; got: {message}"
    );
}

#[test]
fn an_optional_chain_fractional_index_reads_absent_like_node() {
    run_ok(
        "rd11_optional_chain_fractional",
        OPTIONAL_CHAIN_FRACTIONAL_INDEX,
        "-1",
    );
}
