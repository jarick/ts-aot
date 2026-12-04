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
        "ts_aot_rd34_review_{}_{}_{}",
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

const I64_MAX_LITERAL: &str = "export function got(): number { const b: i64[] = [9223372036854775807]; \
     return b[0]; }";

const I64_MAX_MINUS_ONE_LITERAL: &str =
    "export function got(): number { const b: i64[] = [9223372036854775806]; return b[0]; }";

const I64_MIN_LITERAL: &str = "export function got(): number { const b: i64[] = [-9223372036854775808]; \
     return b[0]; }";

const U64_MAX_LITERAL: &str = "export function got(): number { const b: u64[] = [18446744073709551615]; \
     return b[0]; }";

const I64_MAX_PUSH: &str = "export function got(): number { const b: i64[] = [0]; \
     b.push(9223372036854775807); return b[1]; }";

const U64_MAX_PUSH: &str = "export function got(): number { const b: u64[] = [0]; \
     b.push(18446744073709551615); return b[1]; }";

const I64_MAX_ELEMENT_STORE: &str = "export function got(): number { const b: i64[] = [0]; \
     b[0] = 9223372036854775807; return b[0]; }";

const U64_MAX_ELEMENT_STORE: &str = "export function got(): number { const b: u64[] = [0]; \
     b[0] = 18446744073709551615; return b[0]; }";

const I64_OUT_OF_RANGE_LITERAL: &str = "export function got(): number { \
     const b: i64[] = [9223372036854775808]; return b[0]; }";

const U64_OUT_OF_RANGE_LITERAL: &str = "export function got(): number { \
     const b: u64[] = [18446744073709551616]; return b[0]; }";

const I32_OUT_OF_RANGE_LITERAL: &str = "export function got(): number { \
     const b: i32[] = [4294967296]; return b[0]; }";

const I64_EXPONENT_OUT_OF_RANGE: &str = "export function got(): number { \
     const b: i64[] = [1e30]; return b[0]; }";

const I64_FRACTIONAL_EXPONENT: &str = "export function got(): number { \
     const b: i64[] = [1.5e30]; return b[0]; }";

const FRACTIONAL_ELEMENT_STORE: &str = "export function got(): number { const b: i64[] = [0]; \
     b[0] = 0.5; return b[0]; }";

const FRACTIONAL_ELEMENT_STORE_LOOP: &str = "export function got(): number { const b: i64[] = [0]; \
     let i = 0; while (i < 1) { b[i] = 2.75; i = i + 1; } return b[0]; }";

const NUMBER_ELEMENT_STORE_INTO_I32: &str = "export function got(): number { \
     const s: number[] = [1.5]; const b: i32[] = [0]; b[0] = s[0]; return b[0]; }";

const I64_ELEMENT_PUSH_INTO_I32: &str = "export function got(): number { \
     const a: i64[] = [4294967296]; const b: i32[] = [0]; b.push(a[0]); return b[1]; }";

const I64_INTO_I32_ARRAY_LITERAL: &str = "export function got(): number { \
     const a: i64[] = [4294967296]; const b: i32[] = [a[0]]; return b[0]; }";

const I32_PUSH_OUT_OF_RANGE: &str = "export function got(): number { const b: i32[] = [0]; \
     b.push(4294967296); return b[1]; }";

const U8_NEGATIVE_ELEMENT_STORE: &str = "export function got(): number { const b: u8[] = [0]; \
     b[0] = -3; return b[0]; }";

const I64_LOCAL_ELEMENT_INTO_I32: &str = "export function got(): number { const b: i32[] = [0]; \
     let v = 5; b[0] = v; return b[0]; }";

const I32_ELEMENT_PUSH_INTO_I64: &str = "export function got(): number { \
     const a: i32[] = [7]; const b: i64[] = [0]; b.push(a[0]); return b[1]; }";

const OPTIONAL_ARRAY_RETURN: &str = "export function f(a: i64[]|undefined): number[]|undefined { \
     return a; } export function got(): number { const a: i64[] = [1]; f(a); return 1; }";

const READONLY_NUMBER_ARRAY: &str = "export function got(): number { const a: i64[] = [1]; \
     const c: readonly number[] = a; return c[0]; }";

const MONOMORPHIZED_GENERIC_ARRAY: &str = "function id<T>(x: T): T { return x; } \
     export function got(): number { const a: i64[] = [1]; const b: i32[] = id(a); return b[0]; }";

const PROTOTYPE_DEFINE_GETTER: &str = "export function got(): number { const a: number[] = []; \
     return \"__defineGetter__\" in a ? 1 : 0; }";

const PROTOTYPE_DEFINE_SETTER: &str = "export function got(): number { const a: number[] = []; \
     return \"__defineSetter__\" in a ? 1 : 0; }";

const PROTOTYPE_LOOKUP_GETTER: &str = "export function got(): number { const a: number[] = []; \
     return \"__lookupGetter__\" in a ? 1 : 0; }";

const PROTOTYPE_LOOKUP_SETTER: &str = "export function got(): number { const a: number[] = []; \
     return \"__lookupSetter__\" in a ? 1 : 0; }";

const PROTOTYPE_UNSCOPABLES_SYMBOL: &str = "export function got(): number { const a: number[] = []; \
     return \"unscopables\" in a ? 1 : 0; }";

#[test]
fn an_integer_literal_that_fits_i64_is_stored_exactly() {
    run_and_normalize("rd34_i64_max", I64_MAX_LITERAL, "9223372036854776000");
    run_and_normalize(
        "rd34_i64_max_minus_one",
        I64_MAX_MINUS_ONE_LITERAL,
        "9223372036854776000",
    );
    run_and_normalize("rd34_i64_min", I64_MIN_LITERAL, "-9223372036854776000");
}

#[test]
fn an_integer_literal_that_fits_u64_is_stored_exactly() {
    run_and_normalize("rd34_u64_max", U64_MAX_LITERAL, "18446744073709552000");
}

#[test]
fn an_integer_literal_that_fits_is_stored_exactly_through_push_and_element_store() {
    run_and_normalize("rd34_i64_max_push", I64_MAX_PUSH, "9223372036854776000");
    run_and_normalize("rd34_u64_max_push", U64_MAX_PUSH, "18446744073709552000");
    run_and_normalize(
        "rd34_i64_max_element_store",
        I64_MAX_ELEMENT_STORE,
        "9223372036854776000",
    );
    run_and_normalize(
        "rd34_u64_max_element_store",
        U64_MAX_ELEMENT_STORE,
        "18446744073709552000",
    );
}

#[test]
fn an_integer_literal_that_exceeds_the_element_type_is_refused() {
    assert_refused_with(
        "rd34_i64_out_of_range",
        I64_OUT_OF_RANGE_LITERAL,
        "E0430",
        "9223372036854776000",
    );
    assert_aborts_with(
        "rd34_u64_out_of_range",
        U64_OUT_OF_RANGE_LITERAL,
        "18446744073709552000",
        "RangeError",
    );
    assert_refused_with(
        "rd34_i32_out_of_range",
        I32_OUT_OF_RANGE_LITERAL,
        "E0430",
        "4294967296",
    );
    assert_refused_with(
        "rd34_i32_push_out_of_range",
        I32_PUSH_OUT_OF_RANGE,
        "E0430",
        "4294967296",
    );
}

#[test]
fn a_non_integral_or_too_large_number_still_aborts() {
    assert_aborts_with(
        "rd34_i64_exponent",
        I64_EXPONENT_OUT_OF_RANGE,
        "1e+30",
        "RangeError",
    );
    assert_aborts_with(
        "rd34_i64_fractional_exponent",
        I64_FRACTIONAL_EXPONENT,
        "1.5e+30",
        "RangeError",
    );
}

#[test]
fn an_element_store_of_a_float_into_an_integer_array_aborts_instead_of_truncating() {
    assert_aborts_with(
        "rd34_fractional_element_store",
        FRACTIONAL_ELEMENT_STORE,
        "0.5",
        "RangeError",
    );
    assert_aborts_with(
        "rd34_fractional_element_store_loop",
        FRACTIONAL_ELEMENT_STORE_LOOP,
        "2.75",
        "RangeError",
    );
    assert_aborts_with(
        "rd34_number_element_store_into_i32",
        NUMBER_ELEMENT_STORE_INTO_I32,
        "1.5",
        "RangeError",
    );
}

#[test]
fn an_integer_element_that_cannot_be_represented_is_refused() {
    assert_refused_with(
        "rd34_i64_element_push_into_i32",
        I64_ELEMENT_PUSH_INTO_I32,
        "E0430",
        "4294967296",
    );
    assert_refused_with(
        "rd34_i64_into_i32_array_literal",
        I64_INTO_I32_ARRAY_LITERAL,
        "E0430",
        "4294967296",
    );
    assert_refused_with(
        "rd34_u8_negative_element_store",
        U8_NEGATIVE_ELEMENT_STORE,
        "E0430",
        "-3",
    );
    assert_refused_with(
        "rd34_i64_local_element_into_i32",
        I64_LOCAL_ELEMENT_INTO_I32,
        "E0430",
        "5",
    );
}

#[test]
fn a_widening_integer_element_keeps_the_sink_exact() {
    run_and_normalize(
        "rd34_i32_element_push_into_i64",
        I32_ELEMENT_PUSH_INTO_I64,
        "7",
    );
}

#[test]
fn an_array_coercion_through_an_optional_is_refused() {
    assert_refused_with(
        "rd34_optional_array_return",
        OPTIONAL_ARRAY_RETURN,
        "E0430",
        "1",
    );
}

#[test]
fn a_readonly_array_annotation_is_resolved() {
    run_and_normalize("rd34_readonly_number_array", READONLY_NUMBER_ARRAY, "1");
}

#[test]
fn a_monomorphized_generic_array_flow_is_refused() {
    assert_refused_with(
        "rd34_monomorphized_generic_array",
        MONOMORPHIZED_GENERIC_ARRAY,
        "E0430",
        "1",
    );
}

#[test]
fn the_array_prototype_string_members_match_node() {
    run_and_normalize("rd34_proto_define_getter", PROTOTYPE_DEFINE_GETTER, "1");
    run_and_normalize("rd34_proto_define_setter", PROTOTYPE_DEFINE_SETTER, "1");
    run_and_normalize("rd34_proto_lookup_getter", PROTOTYPE_LOOKUP_GETTER, "1");
    run_and_normalize("rd34_proto_lookup_setter", PROTOTYPE_LOOKUP_SETTER, "1");
    run_and_normalize(
        "rd34_proto_unscopables_symbol",
        PROTOTYPE_UNSCOPABLES_SYMBOL,
        "0",
    );
}
