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
    let messages: Vec<String> = out
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.code.as_str() == code)
        .map(|diagnostic| diagnostic.message.clone())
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

const NEGATIVE_COALESCE: &str = "const xs: number[] = [5]; \
     export function at(i: number): number { return xs[i - 1] ?? 0; } \
     export function got(): number { return at(0) * 10 + at(1); }";

const NEGATIVE_COALESCE_LOOP: &str = "const xs: number[] = [5]; \
     function at(i: number): number { return xs[i - 1] ?? 0; } \
     export function got(): number { let total = 0; \
     for (let i = 0; i < 4; i++) { total = total * 10 + at(i); } return total; }";

const LITERAL_ZERO_NEGATIVE_COALESCE: &str = "const xs: number[] = [5]; \
     export function got(): number { const i = 0; return xs[i - 1] ?? 0; }";

const DYNAMIC_INDEX_CHECKS: &str = "const g = [1, 2, 3]; \
     function at(k: number): number { return g[k] ?? -1; } \
     export function got(): number { \
     const ks: number[] = [1.5, -1, 0 / 0, 1 / 0, 1e10, 0, 1, 2]; let total = 0; \
     for (let i = 0; i < ks.length; i++) { total = total * 10 + (at(ks[i]) + 1); } \
     return total; }";

const OPTIONAL_ELEMENT_INDEX_CHECKS: &str = "const g: (number | undefined)[] = [1, undefined, 3]; \
     function at(k: number): number { return g[k] ?? -1; } \
     export function got(): number { \
     const ks: number[] = [1.5, -1, 0 / 0, 1 / 0, 1e10, 0, 1, 2]; let total = 0; \
     for (let i = 0; i < ks.length; i++) { total = total * 10 + (at(ks[i]) + 1); } \
     return total; }";

const OPTIONAL_CHAIN_INDEX_CHECKS: &str = "function at(a: number[] | undefined, k: number): number { \
     return a?.[k] ?? -1; } \
     export function got(): number { const a: number[] = [1, 2, 3]; \
     const ks: number[] = [1.5, -1, 0 / 0, 1 / 0, 1e10, 0, 1, 2]; let total = 0; \
     for (let i = 0; i < ks.length; i++) { total = total * 10 + (at(a, ks[i]) + 1); } \
     return total; }";

const CLASS_FIELD_COALESCE: &str = "class C { xs: number[] = [5]; \
     at(i: number): number { return this.xs[i - 1] ?? 0; } } \
     export function got(): number { const c = new C(); return c.at(0) * 10 + c.at(1); }";

const CAPTURED_LOCAL_COALESCE: &str = "export function got(): number { const xs = [5]; \
     const f = (i: number): number => xs[i - 1] ?? 0; return f(0) * 10 + f(1); }";

const CAPTURED_LOCAL_FRACTIONAL: &str = "export function got(): number { const xs = [1, 2, 3]; \
     const f = (k: number): number => xs[k] ?? -1; return f(1.5); }";

const CANONICAL_INDEXES: &str = "const g = [1, 2, 3]; \
     function at(k: number): number { return g[k] ?? -1; } \
     export function got(): number { return at(0) * 100 + at(1) * 10 + at(2); }";

const NON_NULLISH_FRACTIONAL_READ: &str = "const g = [1, 2, 3]; \
     function at(k: number): number { return g[k]; } \
     export function got(): number { return at(1.5); }";

const NON_NULLISH_NEGATIVE_READ: &str = "const g = [1, 2, 3]; \
     function at(k: number): number { return g[k]; } \
     export function got(): number { return at(-1); }";

const FRACTIONAL_LITERAL_WRITE: &str = "const g: number[] = [1, 2, 3]; g[1.5] = 5; \
     export function got(): number { return g.length; }";

const NEGATIVE_LITERAL_WRITE: &str = "const g: number[] = [1, 2, 3]; g[-1] = 5; \
     export function got(): number { return g.length; }";

#[test]
fn a_negative_dynamic_index_in_a_coalesce_reads_absent_like_node() {
    run_and_normalize("rd16_negative_coalesce", NEGATIVE_COALESCE, "5");
}

#[test]
fn a_loop_of_negative_dynamic_indexes_in_a_coalesce_matches_node() {
    run_and_normalize("rd16_negative_coalesce_loop", NEGATIVE_COALESCE_LOOP, "500");
}

#[test]
fn a_literal_zero_minus_one_index_in_a_coalesce_matches_node() {
    run_and_normalize(
        "rd16_literal_negative_coalesce",
        LITERAL_ZERO_NEGATIVE_COALESCE,
        "0",
    );
}

#[test]
fn fractional_negative_nan_infinite_and_huge_dynamic_indexes_read_absent_like_node() {
    let rust = run_and_normalize("rd16_dynamic_checks", DYNAMIC_INDEX_CHECKS, "234");
    let norm: String = rust.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        norm.contains(
            "let__ts_index=ts_aot_runtime::__ts_aot_array_index_or_absent((k)asf64)asi64;"
        ),
        "a read index must map non-canonical values to the absent index instead of throwing; \
         got:\n{rust}"
    );
}

#[test]
fn dynamic_indexes_over_an_optional_element_type_read_absent_like_node() {
    run_and_normalize(
        "rd16_optional_element_checks",
        OPTIONAL_ELEMENT_INDEX_CHECKS,
        "204",
    );
}

#[test]
fn dynamic_indexes_through_an_optional_chain_read_absent_like_node() {
    run_and_normalize(
        "rd16_optional_chain_checks",
        OPTIONAL_CHAIN_INDEX_CHECKS,
        "234",
    );
}

#[test]
fn a_class_field_array_reads_a_non_canonical_index_as_absent_like_node() {
    run_and_normalize("rd16_class_field", CLASS_FIELD_COALESCE, "5");
}

#[test]
fn a_captured_local_array_reads_a_non_canonical_index_as_absent_like_node() {
    run_and_normalize("rd16_captured_local", CAPTURED_LOCAL_COALESCE, "5");
    run_and_normalize(
        "rd16_captured_local_fractional",
        CAPTURED_LOCAL_FRACTIONAL,
        "-1",
    );
}

#[test]
fn canonical_dynamic_indexes_still_index() {
    run_and_normalize("rd16_canonical_indexes", CANONICAL_INDEXES, "123");
}

#[test]
fn a_non_nullish_fractional_read_still_refuses_at_runtime() {
    run_throws(
        "rd16_non_nullish_fractional",
        NON_NULLISH_FRACTIONAL_READ,
        "is not a valid array index",
    );
}

#[test]
fn a_non_nullish_negative_read_still_refuses_at_runtime() {
    run_throws(
        "rd16_non_nullish_negative",
        NON_NULLISH_NEGATIVE_READ,
        "is not a valid array index",
    );
}

#[test]
fn a_fractional_literal_index_write_is_refused_with_a_diagnostic() {
    let message = refused(FRACTIONAL_LITERAL_WRITE, "E0424");
    assert!(
        message.contains("1.5"),
        "the refusal must name the offending key; got: {message}"
    );
}

#[test]
fn a_negative_literal_index_write_is_refused_with_a_diagnostic() {
    let message = refused(NEGATIVE_LITERAL_WRITE, "E0424");
    assert!(
        message.contains("-1"),
        "the refusal must name the offending key; got: {message}"
    );
}
