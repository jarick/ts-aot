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
        "ts_aot_rd33_review_{}_{}_{}",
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

fn assert_refused_mentioning(
    label: &str,
    source: &str,
    expected_code: &str,
    node_value: &str,
    needle: &str,
) {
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
    let joined = out
        .diagnostics
        .errors()
        .map(|diagnostic| diagnostic.message.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        joined.contains(needle),
        "{label}: the refusal must mention {needle:?}; got:\n{joined}"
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

const I64_TO_I32: &str = "export function got(): number { const a: i64[] = [4294967296]; \
     const b: i32[] = a; return b[0]; }";

const I64_TO_U64: &str = "export function got(): number { const a: i64[] = [-1]; \
     const b: u64[] = a; return b[0]; }";

const NUMBER_TO_F32: &str = "export function got(): number { const a: number[] = [0.1]; \
     const b: f32[] = a; return b[0]; }";

const NUMBER_TO_U64: &str = "export function got(): number { const a: number[] = [-1]; \
     const b: u64[] = a; return b[0]; }";

const NUMBER_TO_I32: &str = "export function got(): number { const a: number[] = [4294967296]; \
     const b: i32[] = a; return b[0]; }";

const NUMBER_TO_I8: &str = "export function got(): number { const a: number[] = [200]; \
     const b: i8[] = a; return b[0]; }";

const NEGATIVE_ZERO: &str = "export function got(): number { const a: number[] = [-0]; \
     const b: i64[] = a; return 1 / b[0]; }";

const WIDEN_I32_TO_I64: &str = "export function got(): number { const a: i32[] = [7]; \
     const b: i64[] = a; return b[0]; }";

const WIDEN_I32_TO_NUMBER: &str = "export function got(): number { const a: i32[] = [7]; \
     const b: number[] = a; return b[0]; }";

const LITERAL_NON_INTEGRAL: &str = "export function got(): number { const b: i64[] = [1.5, 2]; \
     return b[0]; }";

const PUSH_NON_INTEGRAL: &str = "export function got(): number { const b: i64[] = [1]; \
     b.push(0.5); return b[1]; }";

const LENGTH_RHS_CALL: &str = "export function got(): number { let arr: number[] = [1, 2, 3]; \
     const f = (): number => { arr = [4, 5]; return 1; }; arr.length = f(); return arr.length; }";

const LENGTH_RHS_COMPOUND: &str = "export function got(): number { let arr: number[] = [1, 2, 3]; \
     const f = (): number => { arr = [4, 5]; return 1; }; arr.length -= f(); return arr.length; }";

const LENGTH_RHS_STABLE: &str = "export function got(): number { const arr: number[] = [1, 2, 3]; \
     arr.length = 1; return arr.length; }";

const ASSERTION_TO_I32: &str = "export function got(): number { const a: i64[] = [1]; \
     const b = a as i32[]; return b[0]; }";

const RETURNED_AS_I32: &str = "function f(): i32[] { const a: i64[] = [1]; return a; } \
     export function got(): number { return f()[0]; }";

const ARGUMENT_AS_I32: &str = "function f(a: i32[]): number { return a[0]; } \
     export function got(): number { const a: i64[] = [1]; return f(a); }";

#[test]
fn a_narrowing_integer_array_coercion_is_refused() {
    assert_refused_with("rd33_i64_to_i32", I64_TO_I32, "E0430", "4294967296");
    assert_refused_with("rd33_i64_to_u64", I64_TO_U64, "E0430", "-1");
}

#[test]
fn a_narrowing_float_array_coercion_is_refused() {
    assert_refused_with("rd33_number_to_f32", NUMBER_TO_F32, "E0430", "0.1");
}

#[test]
fn a_float_array_coercion_into_a_narrow_integer_aborts_out_of_range() {
    assert_aborts_with("rd33_number_to_u64", NUMBER_TO_U64, "-1", "RangeError");
    assert_aborts_with(
        "rd33_number_to_i32",
        NUMBER_TO_I32,
        "4294967296",
        "RangeError",
    );
    assert_aborts_with("rd33_number_to_i8", NUMBER_TO_I8, "200", "RangeError");
}

#[test]
fn a_widening_numeric_array_coercion_stays_exact() {
    run_and_normalize("rd33_i32_to_i64", WIDEN_I32_TO_I64, "7");
    run_and_normalize("rd33_i32_to_number", WIDEN_I32_TO_NUMBER, "7");
}

#[test]
fn a_negative_zero_element_cannot_enter_an_integer_array() {
    assert_aborts_with(
        "rd33_negative_zero",
        NEGATIVE_ZERO,
        "-Infinity",
        "RangeError",
    );
}

const NEGATIVE_ZERO_STORE: &str = "export function got(): number { \
     const a: i64[] = [1, 2, 3]; a[0] = -0; return 1 / a[0]; }";

const NEGATIVE_ZERO_NUMBER: &str = "export function got(): number { \
     const a: number[] = [-0]; return 1 / a[0] < 0 ? 1 : 0; }";

#[test]
fn a_provably_negative_zero_store_is_refused_and_a_number_element_keeps_it() {
    assert_refused_mentioning(
        "rd33_negative_zero_store",
        NEGATIVE_ZERO_STORE,
        "E0430",
        "-Infinity",
        "negative zero",
    );
    run_and_normalize("rd33_negative_zero_number", NEGATIVE_ZERO_NUMBER, "1");
}

#[test]
fn a_non_integral_literal_element_aborts_instead_of_truncating() {
    assert_aborts_with(
        "rd33_literal_non_integral",
        LITERAL_NON_INTEGRAL,
        "1.5",
        "RangeError",
    );
}

#[test]
fn a_non_integral_pushed_element_aborts_instead_of_truncating() {
    assert_aborts_with(
        "rd33_push_non_integral",
        PUSH_NON_INTEGRAL,
        "0.5",
        "RangeError",
    );
}

#[test]
fn an_unsound_array_coercion_is_refused() {
    assert_refused_with("rd33_assertion_to_i32", ASSERTION_TO_I32, "E0430", "1");
    assert_refused_with("rd33_returned_as_i32", RETURNED_AS_I32, "E0430", "1");
    assert_refused_with("rd33_argument_as_i32", ARGUMENT_AS_I32, "E0430", "1");
}

#[test]
fn an_array_length_assignment_with_a_reassigning_rhs_is_refused() {
    assert_refused_with("rd33_length_rhs_call", LENGTH_RHS_CALL, "E0516", "2");
}

#[test]
fn an_array_length_compound_update_with_a_reassigning_rhs_is_refused() {
    assert_refused_with(
        "rd33_length_rhs_compound",
        LENGTH_RHS_COMPOUND,
        "E0516",
        "2",
    );
}

#[test]
fn an_array_length_write_without_a_reassigning_rhs_is_accepted() {
    run_and_normalize("rd33_length_rhs_stable", LENGTH_RHS_STABLE, "1");
}
