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

fn main_that_prints(package: &str, rust: &str) -> String {
    let tla = if rust.contains("__ts_aot_dispatch_ts_aot_tla_main") {
        format!("{package}::__ts_aot_dispatch_ts_aot_tla_main(&ctx, &[]);")
    } else {
        String::new()
    };
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\n\
         struct NoHost;\n\
         impl Host for NoHost {{}}\n\n\
         fn main() {{\n    \
         let host = NoHost;\n    \
         let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    \
         {tla}\n    \
         println!(\"{{}}\", {package}::got(&ctx));\n}}\n"
    )
}

fn run_and_normalize(package: &str, source: &str, expected: &str) -> String {
    let rust = rust_of(source);
    let main = main_that_prints(package, &rust);
    let stdout = run_generated_crate(package, &rust, &main);
    let printed = stdout.lines().last().unwrap_or_default().trim().to_owned();
    assert_eq!(
        printed, expected,
        "`node --experimental-strip-types` v26.13.1 prints {expected} for this source, so the \
         generated crate must print {expected}; got `{printed}` with stdout:\n{stdout}"
    );
    rust
}

fn run_throws(package: &str, source: &str, needle: &str) {
    let rust = rust_of(source);
    let main = main_that_prints(package, &rust);
    let output = run_generated_crate_output(package, &rust, &main);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success(),
        "the generated crate must abort instead of reading a non-index property; stderr:\n{stderr}"
    );
    assert!(
        stderr.contains(needle),
        "the generated crate must report {needle:?}; stderr:\n{stderr}"
    );
}

const CAPTURED_OPTIONAL_FRACTIONAL: &str = "export function got(): number { \
     const xs: (number | undefined)[] = [1, 2, 3]; \
     const f = (k: number): number => { const v = xs[k]; if (v === undefined) { return -1; } \
     return 1; }; return f(1.5); }";

const CAPTURED_OPTIONAL_LITERAL_BEYOND: &str = "export function got(): number { \
     const xs: (number | undefined)[] = [1, 2, 3]; \
     const f = (): number => { const v = xs[9]; if (v === undefined) { return -1; } return 1; }; \
     return f(); }";

const CAPTURED_OPTIONAL_MATRIX: &str = "export function got(): number { \
     const xs: (number | undefined)[] = [1, 2, 3]; \
     const f = (k: number): number => { const v = xs[k]; if (v === undefined) { return -1; } \
     return v * 10; }; \
     return f(1.5) * 100000 + f(-1) * 10000 + f(0 / 0) * 1000 + f(1 / 0) * 100 + f(1e10) * 10 \
     + f(0) + f(1) + f(2); }";

const CAPTURED_OPTIONAL_ELEMENT: &str = "export function got(): number { \
     const xs: (number | undefined)[] = [1, undefined, 3]; \
     const f = (k: number): number => { const v = xs[k]; if (v === undefined) { return -1; } \
     return v; }; return f(1) * 100 + f(1.5); }";

const CAPTURED_OPTIONAL_NESTED_CLOSURE: &str = "export function got(): number { \
     const xs: (number | undefined)[] = [1, 2, 3]; \
     const f = (k: number): number => { \
     const g = (j: number): number => { const v = xs[j]; if (v === undefined) { return -1; } \
     return v; }; return g(k); }; return f(1.5); }";

const CAPTURED_OPTIONAL_CLASS_FIELD: &str = "export function got(): number { \
     const k: number = 1.5; const xs: (number | undefined)[] = [1, 2, 3]; \
     class C { v: number = ((): number => { const x = xs[k]; if (x === undefined) { return -1; } \
     return x; })(); } const c = new C(); return c.v; }";

const CAPTURED_OPTIONAL_CLASS_METHOD: &str = "export function got(): number { \
     const xs: (number | undefined)[] = [1, 2, 3]; \
     class C { at(k: number): number { const x = xs[k]; if (x === undefined) { return -1; } \
     return x; } } const c = new C(); return c.at(1.5); }";

const CAPTURED_OPTIONAL_COALESCE: &str = "export function got(): number { \
     const xs: (number | undefined)[] = [1, 2, 3]; \
     const f = (k: number): number => xs[k] ?? -1; return f(1.5); }";

const CAPTURED_OPTIONAL_COALESCE_LITERAL: &str = "export function got(): number { \
     const xs: (number | undefined)[] = [1, 2, 3]; \
     const f = (): number => xs[9] ?? -1; return f(); }";

const CAPTURED_PLAIN_NUMBER_FRACTIONAL: &str = "export function got(): number { \
     const xs: number[] = [1, 2, 3]; \
     const f = (k: number): number => xs[k] + 1; return f(1.5); }";

#[test]
fn a_captured_optional_array_read_of_a_fractional_index_is_absent_like_node() {
    run_and_normalize(
        "cr104_captured_optional_fractional",
        CAPTURED_OPTIONAL_FRACTIONAL,
        "-1",
    );
}

#[test]
fn a_captured_optional_array_read_of_a_literal_beyond_the_length_is_absent_like_node() {
    run_and_normalize(
        "cr104_captured_optional_literal_beyond",
        CAPTURED_OPTIONAL_LITERAL_BEYOND,
        "-1",
    );
}

#[test]
fn a_captured_optional_array_read_matrix_matches_node() {
    let rust = run_and_normalize(
        "cr104_captured_optional_matrix",
        CAPTURED_OPTIONAL_MATRIX,
        "-111050",
    );
    let norm: String = rust.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        norm.contains("__ts_aot_array_get_or_default::<Option<f64>>("),
        "a captured `Option`-element read must reach the absent-aware helper; got:\n{rust}"
    );
    assert!(
        !norm.contains("__ts_aot_array_index(("),
        "a captured `Option`-element read must not go through the throwing index helper; \
         got:\n{rust}"
    );
}

#[test]
fn a_captured_optional_element_read_matches_node() {
    run_and_normalize(
        "cr104_captured_optional_element",
        CAPTURED_OPTIONAL_ELEMENT,
        "-101",
    );
}

#[test]
fn a_captured_optional_array_read_inside_a_nested_closure_is_absent_like_node() {
    run_and_normalize(
        "cr104_captured_optional_nested",
        CAPTURED_OPTIONAL_NESTED_CLOSURE,
        "-1",
    );
}

#[test]
fn a_captured_optional_array_read_in_a_class_field_initializer_is_absent_like_node() {
    run_and_normalize(
        "cr104_captured_optional_class_field",
        CAPTURED_OPTIONAL_CLASS_FIELD,
        "-1",
    );
}

#[test]
fn a_captured_optional_array_read_in_a_class_method_is_absent_like_node() {
    run_and_normalize(
        "cr104_captured_optional_class_method",
        CAPTURED_OPTIONAL_CLASS_METHOD,
        "-1",
    );
}

#[test]
fn a_captured_optional_array_read_in_a_coalesce_is_absent_like_node() {
    run_and_normalize(
        "cr104_captured_optional_coalesce",
        CAPTURED_OPTIONAL_COALESCE,
        "-1",
    );
    run_and_normalize(
        "cr104_captured_optional_coalesce_literal",
        CAPTURED_OPTIONAL_COALESCE_LITERAL,
        "-1",
    );
}

#[test]
fn a_captured_plain_number_array_read_of_a_fractional_index_still_refuses() {
    run_throws(
        "cr104_captured_plain_fractional",
        CAPTURED_PLAIN_NUMBER_FRACTIONAL,
        "is not a valid array index",
    );
}
