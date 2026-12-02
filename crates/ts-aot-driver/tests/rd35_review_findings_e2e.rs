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
        "ts_aot_rd35_review_{}_{}_{}",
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

fn assert_refused_with(label: &str, source: &str, expected_code: &str, node_value: &str) {
    assert_eq!(
        node_prints(label, source),
        node_value,
        "{label}: `node --experimental-strip-types` v26.13.1 prints {node_value} for this source, \
         which this target cannot reproduce, so the source must be refused"
    );
    let out = compile(source);
    let codes: Vec<&str> = out
        .diagnostics
        .errors()
        .map(|diagnostic| diagnostic.code.as_str())
        .collect();
    assert!(
        codes.contains(&expected_code),
        "{label}: the source must be refused with {expected_code}; got {codes:?} with diagnostics \
         {:?}",
        out.diagnostics
    );
    assert!(
        out.rust_source.is_none(),
        "{label}: a refused source must not emit Rust; got:\n{:?}",
        out.rust_source
    );
}

fn assert_aborts_with(label: &str, source: &str, node_value: &str, needle: &str) {
    assert_eq!(
        node_prints(label, source),
        node_value,
        "{label}: `node --experimental-strip-types` v26.13.1 prints {node_value} for this source, \
         which this target cannot reproduce, so the crate must abort instead of truncating"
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

const I64_MIN_DECLARATOR: &str = "export function got(): number { const x: i64 = -9223372036854775808; \
     return x; }";

const I64_MAX_DECLARATOR: &str = "export function got(): number { const x: i64 = 9223372036854775807; \
     return x; }";

const U64_MAX_DECLARATOR: &str = "export function got(): number { const x: u64 = 18446744073709551615; \
     return x; }";

const U8_THAT_FITS: &str = "export function got(): number { const x: u8 = 128; return x; }";

const NUMBER_ABOVE_TWO_TO_53: &str = "export function got(): number { const x: number = 9007199254740993; \
     return x; }";

const NESTED_NEGATION: &str = "export function got(): number { return -(-9223372036854775807); }";

const I64_DECLARATOR_ABOVE_RANGE: &str = "export function got(): number { \
     const x: i64 = 9223372036854775808; return x; }";

const I64_DECLARATOR_U64_MAX: &str = "export function got(): number { \
     const x: i64 = 18446744073709551615; return x; }";

const I32_DECLARATOR_ABOVE_RANGE: &str = "export function got(): number { \
     const x: i32 = 9007199254740993; return x; }";

const I32_DECLARATOR_TWO_TO_31: &str = "export function got(): number { const x: i32 = 2147483648; \
     return x; }";

const I8_DECLARATOR_ABOVE_RANGE: &str =
    "export function got(): number { const x: i8 = 128; return x; }";

const U8_DECLARATOR_ABOVE_RANGE: &str =
    "export function got(): number { const x: u8 = 300; return x; }";

const I64_ASSIGNMENT_ABOVE_RANGE: &str = "export function got(): number { let x: i64 = 1; \
     x = 9223372036854775808; return x; }";

const I32_ASSIGNMENT_ABOVE_RANGE: &str = "export function got(): number { let x: i32 = 1; \
     x = 9007199254740993; return x; }";

const I64_CLASS_FIELD_ABOVE_RANGE: &str = "class C { x: i64 = 9223372036854775808; } \
     export function got(): number { const c = new C(); return c.x; }";

const I64_ARGUMENT_ABOVE_RANGE: &str = "function f(v: i64): i64 { return v; } \
     export function got(): number { return f(18446744073709551615); }";

const I64_ARGUMENT_TWO_TO_63: &str = "function f(v: i64): i64 { return v; } \
     export function got(): number { return f(9223372036854775808); }";

const I64_RETURN_ABOVE_RANGE: &str = "function f(): i64 { return 9223372036854775808; } \
     export function got(): number { return f(); }";

const I64_GLOBAL_ABOVE_RANGE: &str = "const g: i64 = 9223372036854775808; \
     export function got(): number { return g; }";

const I64_SWITCH_CASE_ABOVE_RANGE: &str = "export function got(): number { const x: i64 = 1; \
     switch (x) { case 9223372036854775808: return 1; default: return 0; } }";

const I64_ARRAY_NESTED_NEGATION: &str = "export function got(): number { const b: i64[] = [0]; \
     b[0] = -(-9223372036854775807); return b[0]; }";

const I64_COMPOUND_SCALAR_ABOVE_RANGE: &str = "export function got(): number { let x: i64 = 1; \
     x += 9223372036854775808; return x; }";

const I64_COMPOUND_HALF: &str = "export function got(): number { const b: i64[] = [0]; \
     b[0] += 0.5; return b[0]; }";

const I64_COMPOUND_TWO_AND_A_HALF: &str = "export function got(): number { const b: i64[] = [3]; \
     b[0] *= 2.5; return b[0]; }";

const I64_COMPOUND_TWO: &str = "export function got(): number { const b: i64[] = [0]; \
     b[0] -= 2; return b[0]; }";

const I64_COMPOUND_MAX: &str = "export function got(): number { const b: i64[] = [0]; \
     b[0] += 9223372036854775807; return b[0]; }";

const I64_COMPOUND_SHIFT: &str = "export function got(): number { const b: i64[] = [0]; \
     b[0] <<= 1; return b[0]; }";

const U8_COMPOUND_300: &str = "export function got(): number { const b: u8[] = [0]; \
     b[0] += 300; return b[0]; }";

const I8_COMPOUND_128: &str = "export function got(): number { const b: i8[] = [0]; \
     b[0] += 128; return b[0]; }";

const I64_COMPOUND_ABOVE_RANGE: &str = "export function got(): number { const b: i64[] = [0]; \
     b[0] += 9223372036854775808; return b[0]; }";

const NUMBER_SUM: &str = "export function got(): number { const x: number = 9007199254740993; \
     return x + 1; }";

const NUMBER_PRODUCT: &str = "export function got(): number { const x: number = 9007199254740993; \
     return x * 2; }";

const NUMBER_REMAINDER: &str = "export function got(): number { const x: number = 9007199254740993; \
     return x % 2; }";

const I64_SUM: &str =
    "export function got(): number { const x: i64 = 9007199254740992; return x + 1; }";

const I64_PRODUCT: &str = "export function got(): number { const x: i64 = 9007199254740992; \
     return x * 2; }";

const I64_REMAINDER: &str = "export function got(): number { const x: i64 = 9007199254740992; \
     return x % 2; }";

const I64_MAX_REMAINDER: &str = "export function got(): number { const x: i64 = 9223372036854775807; \
     return x % 2; }";

const U64_MAX_SUM: &str = "export function got(): number { const x: u64 = 18446744073709551615; \
     return x + 1; }";

const CHECKED_CONVERSION_SOURCE: &str = "pub fn narrow(value: i64) -> i32 { \
     ts_aot_runtime::__ts_aot_array_integer_element_from::<i32, i64>(value) }";

#[test]
fn an_exact_integer_literal_that_fits_its_scalar_sink_is_stored_exactly() {
    run_and_normalize("rd35_i64_min", I64_MIN_DECLARATOR, "-9223372036854776000");
    run_and_normalize("rd35_i64_max", I64_MAX_DECLARATOR, "9223372036854776000");
    run_and_normalize("rd35_u64_max", U64_MAX_DECLARATOR, "18446744073709552000");
    run_and_normalize("rd35_u8_fits", U8_THAT_FITS, "128");
    run_and_normalize(
        "rd35_f64_above_two_to_53",
        NUMBER_ABOVE_TWO_TO_53,
        "9007199254740992",
    );
}

#[test]
fn an_exact_integer_literal_wider_than_its_scalar_sink_aborts_instead_of_breaking_the_crate() {
    assert_aborts_with(
        "rd35_i64_declarator_above_range",
        I64_DECLARATOR_ABOVE_RANGE,
        "9223372036854776000",
        "RangeError",
    );
    assert_aborts_with(
        "rd35_i64_declarator_u64_max",
        I64_DECLARATOR_U64_MAX,
        "18446744073709552000",
        "RangeError",
    );
    assert_aborts_with(
        "rd35_i32_declarator_above_range",
        I32_DECLARATOR_ABOVE_RANGE,
        "9007199254740992",
        "RangeError",
    );
    assert_aborts_with(
        "rd35_i32_declarator_two_to_31",
        I32_DECLARATOR_TWO_TO_31,
        "2147483648",
        "RangeError",
    );
    assert_aborts_with(
        "rd35_i8_declarator_above_range",
        I8_DECLARATOR_ABOVE_RANGE,
        "128",
        "RangeError",
    );
    assert_aborts_with(
        "rd35_u8_declarator_above_range",
        U8_DECLARATOR_ABOVE_RANGE,
        "300",
        "RangeError",
    );
    assert_aborts_with(
        "rd35_i64_assignment_above_range",
        I64_ASSIGNMENT_ABOVE_RANGE,
        "9223372036854776000",
        "RangeError",
    );
    assert_aborts_with(
        "rd35_i32_assignment_above_range",
        I32_ASSIGNMENT_ABOVE_RANGE,
        "9007199254740992",
        "RangeError",
    );
    assert_aborts_with(
        "rd35_i64_class_field_above_range",
        I64_CLASS_FIELD_ABOVE_RANGE,
        "9223372036854776000",
        "RangeError",
    );
    assert_aborts_with(
        "rd35_i64_argument_above_range",
        I64_ARGUMENT_ABOVE_RANGE,
        "18446744073709552000",
        "RangeError",
    );
    assert_aborts_with(
        "rd35_i64_argument_two_to_63",
        I64_ARGUMENT_TWO_TO_63,
        "9223372036854776000",
        "RangeError",
    );
    assert_aborts_with(
        "rd35_i64_return_above_range",
        I64_RETURN_ABOVE_RANGE,
        "9223372036854776000",
        "RangeError",
    );
    assert_aborts_with(
        "rd35_i64_compound_scalar_above_range",
        I64_COMPOUND_SCALAR_ABOVE_RANGE,
        "9223372036854776000",
        "RangeError",
    );
}

#[test]
fn an_integer_switch_case_outside_the_discriminant_type_is_dropped_with_a_warning() {
    let label = "rd35_switch_case_above_range";
    assert_eq!(
        node_prints(label, I64_SWITCH_CASE_ABOVE_RANGE),
        "0",
        "{label}: node --experimental-strip-types accepts the never-matching case"
    );
    let out = compile(I64_SWITCH_CASE_ABOVE_RANGE);
    assert!(
        !out.has_errors(),
        "{label}: a never-matching integer case must not be refused; got {:?}",
        out.diagnostics
    );
    assert!(
        out.diagnostics
            .iter()
            .any(|d| d.code.as_str() == "P0006" && d.message.contains("9223372036854775808")),
        "{label}: the dropped case must be reported as a P0006 warning; got {:?}",
        out.diagnostics
    );
    let rust = out
        .rust_source
        .expect("a dropped case must still emit a crate");
    assert!(
        !rust.contains("9223372036854775808"),
        "{label}: the unrepresentable pattern literal must not reach the generated match; got:\n{rust}"
    );
    let stdout = run_generated_crate(
        "rd35_switch_drop",
        &rust,
        &main_that_prints("rd35_switch_drop"),
    );
    let printed = stdout.lines().last().unwrap_or_default().trim().to_owned();
    assert_eq!(
        printed, "0",
        "{label}: the generated crate must print 0; got `{printed}` with stdout:\n{stdout}"
    );
}

#[test]
fn an_out_of_range_integer_global_initializer_is_refused() {
    assert_refused_with(
        "rd35_global_above_range",
        I64_GLOBAL_ABOVE_RANGE,
        "E0430",
        "9223372036854776000",
    );
}

#[test]
fn a_nested_arithmetic_literal_position_keeps_its_exact_integer_type() {
    run_and_normalize(
        "rd35_nested_negation",
        NESTED_NEGATION,
        "9223372036854776000",
    );
    assert_aborts_with(
        "rd35_array_nested_negation",
        I64_ARRAY_NESTED_NEGATION,
        "9223372036854776000",
        "RangeError",
    );
}

#[test]
fn an_integer_arithmetic_expression_around_a_large_exact_literal_matches_node() {
    run_and_normalize("rd35_number_sum", NUMBER_SUM, "9007199254740992");
    run_and_normalize("rd35_number_product", NUMBER_PRODUCT, "18014398509481984");
    run_and_normalize("rd35_number_remainder", NUMBER_REMAINDER, "0");
    run_and_normalize("rd35_i64_sum", I64_SUM, "9007199254740992");
    run_and_normalize("rd35_i64_product", I64_PRODUCT, "18014398509481984");
    run_and_normalize("rd35_i64_remainder", I64_REMAINDER, "0");
    run_and_normalize("rd35_i64_max_remainder", I64_MAX_REMAINDER, "0");
    run_and_normalize("rd35_u64_max_sum", U64_MAX_SUM, "18446744073709552000");
}

#[test]
fn a_compound_update_on_an_integer_array_goes_through_the_checked_element_sink() {
    assert_aborts_with("rd35_compound_half", I64_COMPOUND_HALF, "0.5", "RangeError");
    assert_aborts_with(
        "rd35_compound_two_and_a_half",
        I64_COMPOUND_TWO_AND_A_HALF,
        "7.5",
        "RangeError",
    );
    run_and_normalize("rd35_compound_two", I64_COMPOUND_TWO, "-2");
    run_and_normalize("rd35_compound_max", I64_COMPOUND_MAX, "9223372036854776000");
    run_and_normalize("rd35_compound_shift", I64_COMPOUND_SHIFT, "0");
}

#[test]
fn a_compound_update_of_an_out_of_range_integer_literal_is_refused() {
    assert_refused_with("rd35_compound_u8_300", U8_COMPOUND_300, "E0430", "300");
    assert_refused_with("rd35_compound_i8_128", I8_COMPOUND_128, "E0430", "128");
    assert_refused_with(
        "rd35_compound_above_range",
        I64_COMPOUND_ABOVE_RANGE,
        "E0430",
        "9223372036854776000",
    );
}

#[test]
fn the_checked_array_element_conversion_is_callable_from_a_generated_crate() {
    let stdout = run_generated_crate(
        "rd35_checked_conversion",
        CHECKED_CONVERSION_SOURCE,
        "fn main() { println!(\"{}\", rd35_checked_conversion::narrow(7)); }\n",
    );
    assert_eq!(stdout.lines().last().unwrap_or_default().trim(), "7");
    let output = run_generated_crate_output(
        "rd35_checked_conversion_abort",
        CHECKED_CONVERSION_SOURCE,
        "fn main() { println!(\"{}\", rd35_checked_conversion_abort::narrow(4294967296)); }\n",
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success(),
        "an out-of-range checked conversion must abort; stdout:\n{}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert!(
        stderr.contains("RangeError"),
        "the abort must report a RangeError; stderr:\n{stderr}"
    );
}
