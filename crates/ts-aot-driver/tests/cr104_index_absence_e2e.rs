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

const STRING_FRACTIONAL: &str = "export function got(): number { const c = \"abc\"[1.5]; \
     if (c === undefined) { return -1; } return 1; }";

const STRING_CANONICAL_ZERO: &str = "export function got(): number { const c = \"abc\"[0]; \
     if (c === undefined) { return -1; } return c.length; }";

const STRING_OUT_OF_RANGE: &str = "export function got(): number { const c = \"abc\"[3]; \
     if (c === undefined) { return -1; } return 1; }";

const STRING_NEGATIVE_DYNAMIC: &str = "export function got(): number { const k: number = -1; \
     const c = \"abc\"[k]; if (c === undefined) { return -1; } return 1; }";

const STRING_NAN_INFINITE_HUGE: &str = "export function got(): number { \
     const a = \"abc\"[0 / 0]; const b = \"abc\"[1 / 0]; const c = \"abc\"[1e10]; \
     return (a === undefined ? 1 : 0) + (b === undefined ? 10 : 0) + (c === undefined ? 100 : 0); }";

const STRING_VARIABLE_DYNAMIC: &str = "export function got(): number { \
     const s: string = \"abc\"; const k: number = 1.5; const c = s[k]; \
     if (c === undefined) { return -1; } return 1; }";

const STRING_OPTIONAL_CHAIN: &str = "function at(a: string | undefined, i: number): \
     string | undefined { return a?.[i]; } export function got(): number { \
     const r = at(\"abc\", 1.5); if (r === undefined) { return -1; } return 1; }";

const STRING_LENGTH_LITERAL: &str = "export function got(): number { return \"abc\".length; }";

const IN_NON_CANONICAL: &str = "const g: number[] = [1, 2, 3]; \
     export function got(): number { return (1.5 in g ? 1 : 0) + (-1 in g ? 10 : 0) \
     + (0 / 0 in g ? 100 : 0) + (1e10 in g ? 1000 : 0); }";

const IN_PRESENT_AND_LENGTH: &str = "const g: number[] = [1, 2, 3]; \
     export function got(): number { return (0 in g ? 1 : 0) + (2 in g ? 10 : 0) \
     + (3 in g ? 100 : 0) + (\"length\" in g ? 1000 : 0); }";

const IN_STRING_KEYS: &str = "const g: number[] = [1, 2, 3]; \
     export function got(): number { return (\"x\" in g ? 1 : 0) + (\"01\" in g ? 10 : 0) \
     + (\"0\" in g ? 100 : 0); }";

#[test]
fn a_fractional_string_index_is_undefined_like_node() {
    let rust = run_and_normalize("cr104_string_fractional", STRING_FRACTIONAL, "-1");
    let norm: String = rust.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        norm.contains("__ts_aot_string_char_at_optional"),
        "a string index must go through the absent-aware string helper; got:\n{rust}"
    );
}

#[test]
fn a_canonical_string_index_still_reads_the_character() {
    run_and_normalize("cr104_string_canonical", STRING_CANONICAL_ZERO, "1");
}

#[test]
fn a_canonical_string_index_beyond_the_length_is_undefined_like_node() {
    run_and_normalize("cr104_string_out_of_range", STRING_OUT_OF_RANGE, "-1");
}

#[test]
fn a_negative_dynamic_string_index_is_undefined_like_node() {
    run_and_normalize("cr104_string_negative", STRING_NEGATIVE_DYNAMIC, "-1");
}

#[test]
fn nan_infinite_and_huge_string_indexes_are_undefined_like_node() {
    run_and_normalize("cr104_string_nan_huge", STRING_NAN_INFINITE_HUGE, "111");
}

#[test]
fn a_string_typed_variable_indexed_by_a_fraction_is_undefined_like_node() {
    run_and_normalize("cr104_string_variable", STRING_VARIABLE_DYNAMIC, "-1");
}

#[test]
fn an_optional_chain_string_index_of_a_fraction_is_undefined_like_node() {
    run_and_normalize("cr104_string_chain", STRING_OPTIONAL_CHAIN, "-1");
}

#[test]
fn a_string_literal_length_still_reads_three() {
    run_and_normalize("cr104_string_length", STRING_LENGTH_LITERAL, "3");
}

#[test]
fn a_non_canonical_in_key_on_an_array_is_false_like_node() {
    run_and_normalize("cr104_in_non_canonical", IN_NON_CANONICAL, "0");
}

#[test]
fn a_present_in_key_and_length_are_true_like_node() {
    run_and_normalize("cr104_in_present", IN_PRESENT_AND_LENGTH, "1011");
}

#[test]
fn non_index_string_in_keys_on_an_array_are_false_like_node() {
    run_and_normalize("cr104_in_string_keys", IN_STRING_KEYS, "100");
}
