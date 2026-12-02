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

fn compact(rust: &str) -> String {
    rust.chars().filter(|c| !c.is_whitespace()).collect()
}

fn main_that_prints(package: &str, tla: bool) -> String {
    let tla_call = if tla {
        format!("{package}::__ts_aot_dispatch_ts_aot_tla_main(&ctx, &[]);\n    ")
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
         {tla_call}println!(\"{{}}\", {package}::got(&ctx));\n}}\n"
    )
}

fn run_ok(package: &str, source: &str, expected: &str, tla: bool) -> String {
    let rust = rust_of(source);
    let stdout = run_generated_crate(package, &rust, &main_that_prints(package, tla));
    let printed = stdout.lines().last().unwrap_or_default().trim().to_owned();
    assert_eq!(
        printed, expected,
        "`node --experimental-strip-types` prints {expected} for this source, so the generated \
         crate must print {expected}; got `{printed}` with stdout:\n{stdout}"
    );
    compact(&rust)
}

fn run_throws(package: &str, source: &str, needle: &str) {
    let rust = rust_of(source);
    let output = run_generated_crate_output(package, &rust, &main_that_prints(package, true));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success(),
        "the generated crate must abort on an invalid array length; stderr:\n{stderr}"
    );
    assert!(
        stderr.contains(needle),
        "the generated crate must report {needle:?}; stderr:\n{stderr}"
    );
}

const TRUNCATE_TO_ZERO: &str = "const g: number[] = [1, 2, 3]; \
     export function got(): number { g.length = 0; return g.length; }";

const TRUNCATE_TO_ONE: &str = "const g: number[] = [1, 2, 3]; \
     export function got(): number { g.length = 1; return g[0] + g.length; }";

const SAME_LENGTH: &str = "const g: number[] = [1, 2, 3]; \
     export function got(): number { g.length = 3; return g[0] + g[1] + g[2]; }";

const EXTEND_OPTIONAL: &str = "const g: (number | undefined)[] = [1, 2, 3]; \
     export function got(): number { g.length = 5; return g.length; }";

const EXTEND_OPTIONAL_READS_HOLE: &str = "const g: (number | undefined)[] = [1, 2, 3]; \
     export function got(): number { g.length = 5; return g[4] ?? 7; }";

const EXTEND_DENSE: &str = "const g: number[] = [1, 2, 3]; \
     export function got(): number { g.length = 5; return g.length; }";

const FRACTIONAL: &str = "const g: number[] = [1, 2, 3]; \
     export function got(): number { g.length = 1.5; return g.length; }";

const NEGATIVE: &str = "const g: number[] = [1, 2, 3]; \
     export function got(): number { g.length = -1; return g.length; }";

const TOO_LARGE: &str = "const g: number[] = [1, 2, 3]; \
     export function got(): number { g.length = 4294967296; return g.length; }";

const POSTFIX_INCREMENT: &str = "const g: (number | undefined)[] = [1, 2, 3]; \
     export function got(): number { const v = g.length++; return v * 10 + g.length; }";

const PREFIX_INCREMENT: &str = "const g: (number | undefined)[] = [1, 2, 3]; \
     export function got(): number { const v = ++g.length; return v * 10 + g.length; }";

const PLUS_EQUALS: &str = "const g: (number | undefined)[] = [1, 2, 3]; \
     export function got(): number { g.length += 2; return g.length; }";

const ASSIGNMENT_VALUE: &str = "const g: number[] = [1, 2, 3]; \
     export function got(): number { const v = (g.length = 2); return v * 10 + g.length; }";

const LOCAL_ARRAY: &str = "export function got(): number { \
     const a: number[] = [1, 2, 3]; a.length = 0; return a.length; }";

const PARAMETER_ARRAY: &str = "export function got(): number { \
     const a: number[] = [1, 2, 3]; return f(a); } \
     function f(a: number[]): number { a.length = 0; return a.length; }";

const CAPTURED_ARRAY: &str = "export function got(): number { \
     const a: number[] = [1, 2, 3]; const f = () => { a.length = 0; return a.length; }; \
     return f(); }";

const CLASS_FIELD_ARRAY: &str = "export class C { a: number[] = [1, 2, 3]; \
     m(): number { this.a.length = 0; return this.a.length; } } \
     export function got(): number { return new C().m(); }";

const VARIABLE_RHS: &str = "const g: number[] = [1, 2, 3]; \
     export function got(): number { const n: number = 2; g.length = n; return g.length; }";

const LOGICAL_COMPOUND: &str = "const g: number[] = [1, 2, 3]; \
     export function got(): number { g.length ||= 5; return g.length; }";

#[test]
fn truncating_an_owned_global_array_length_shrinks_it() {
    let norm = run_ok("cr_d_truncate_zero", TRUNCATE_TO_ZERO, "0", true);
    assert!(
        norm.contains("__ts_aot_array_truncate(&mut*::core::ptr::addr_of_mut!(g),"),
        "the truncation must go through the owned global; got:\n{norm}"
    );
}

#[test]
fn truncating_to_one_keeps_the_first_element() {
    run_ok("cr_d_truncate_one", TRUNCATE_TO_ONE, "2", true);
}

#[test]
fn assigning_the_same_length_keeps_the_array() {
    run_ok("cr_d_same_len", SAME_LENGTH, "6", true);
}

#[test]
fn extending_a_global_optional_array_is_refused_at_runtime() {
    let rust = rust_of(EXTEND_OPTIONAL);
    assert!(
        compact(&rust).contains("__ts_aot_array_truncate(&mut*::core::ptr::addr_of_mut!(g),"),
        "an extension that would create holes must go through the truncation helper, which \
         refuses to grow the dense representation; got:\n{rust}"
    );
    run_throws("cr_d_extend_opt", EXTEND_OPTIONAL, "RangeError:");
}

#[test]
fn extending_a_global_optional_array_is_refused_before_a_hole_can_be_read() {
    run_throws(
        "cr_d_extend_opt_hole",
        EXTEND_OPTIONAL_READS_HOLE,
        "RangeError:",
    );
}

#[test]
fn extending_a_dense_global_array_is_refused_at_runtime() {
    run_throws("cr_d_extend_dense", EXTEND_DENSE, "RangeError:");
}

#[test]
fn a_fractional_array_length_throws_a_range_error() {
    run_throws(
        "cr_d_fractional",
        FRACTIONAL,
        "RangeError: Invalid array length",
    );
}

#[test]
fn a_negative_array_length_throws_a_range_error() {
    run_throws(
        "cr_d_negative",
        NEGATIVE,
        "RangeError: Invalid array length",
    );
}

#[test]
fn an_array_length_above_the_js_limit_throws_a_range_error() {
    run_throws(
        "cr_d_too_large",
        TOO_LARGE,
        "RangeError: Invalid array length",
    );
}

#[test]
fn a_postfix_increment_of_a_length_that_would_grow_is_refused() {
    run_throws("cr_d_post_inc", POSTFIX_INCREMENT, "RangeError:");
}

#[test]
fn a_prefix_increment_of_a_length_that_would_grow_is_refused() {
    run_throws("cr_d_pre_inc", PREFIX_INCREMENT, "RangeError:");
}

#[test]
fn a_plus_equals_that_would_grow_a_length_is_refused() {
    run_throws("cr_d_plus_eq", PLUS_EQUALS, "RangeError:");
}

#[test]
fn the_assignment_expression_evaluates_to_the_new_length() {
    run_ok("cr_d_assign_value", ASSIGNMENT_VALUE, "22", true);
}

#[test]
fn a_local_array_length_can_be_truncated() {
    run_ok("cr_d_local", LOCAL_ARRAY, "0", false);
}

#[test]
fn a_parameter_array_length_can_be_truncated() {
    run_ok("cr_d_param", PARAMETER_ARRAY, "0", false);
}

#[test]
fn a_captured_array_length_can_be_truncated() {
    run_ok("cr_d_captured", CAPTURED_ARRAY, "0", false);
}

#[test]
fn a_class_field_array_length_can_be_truncated() {
    run_ok("cr_d_class_field", CLASS_FIELD_ARRAY, "0", false);
}

#[test]
fn a_variable_length_rhs_is_accepted() {
    run_ok("cr_d_var_rhs", VARIABLE_RHS, "2", true);
}

#[test]
fn a_logical_compound_assignment_to_an_array_length_is_refused() {
    let out = compile(LOGICAL_COMPOUND);
    assert!(
        out.has_errors(),
        "a logical compound assignment to `.length` must be refused; diagnostics: {:?}",
        out.diagnostics
    );
    assert!(
        out.diagnostics.iter().any(|d| d.message.contains("length")),
        "the refusal must name the array `length`; diagnostics: {:?}",
        out.diagnostics
    );
}
