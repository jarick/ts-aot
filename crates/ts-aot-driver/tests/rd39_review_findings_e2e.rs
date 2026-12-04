use std::fmt::Write as _;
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

fn node_lines(label: &str, source: &str, calls: &[&str]) -> Vec<String> {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_rd39_{}_{}_{}",
        std::process::id(),
        label,
        counter
    ));
    std::fs::create_dir_all(&dir).expect("create the node fixture directory");
    let _directory = NodeFixtureDirectory(dir.clone());
    let file = dir.join("fixture.ts");
    let mut script = String::from(source);
    for call in calls {
        let call = if call.contains('(') {
            (*call).to_owned()
        } else {
            format!("{call}()")
        };
        let _ = writeln!(script, "console.log(String({call}));");
    }
    script.push('\n');
    std::fs::write(&file, script).expect("write the node fixture");
    let output = std::process::Command::new("node")
        .arg("--experimental-strip-types")
        .arg(&file)
        .output()
        .expect("run node --experimental-strip-types");
    assert!(
        output.status.success(),
        "{label}: node --experimental-strip-types must run the fixture;\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|line| line.trim().to_owned())
        .collect()
}

fn expected_lines(expected: &[&str]) -> Vec<String> {
    expected.iter().map(|value| (*value).to_owned()).collect()
}

fn main_printing(calls: &[String]) -> String {
    let mut body = String::new();
    for call in calls {
        let _ = writeln!(body, "    println!(\"{{}}\", {call});");
    }
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\nstruct NoHost;\nimpl Host for NoHost {{}}\n\n\
         fn main() {{\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n{body}}}\n"
    )
}

fn aot_call(package: &str, call: &str) -> String {
    let (name, args) = match call.split_once('(') {
        Some((name, args)) => (name, args),
        None => (call, ")"),
    };
    if args == ")" {
        format!("{package}::{name}(&ctx)")
    } else {
        format!("{package}::{name}(&ctx, {args}")
    }
}

fn main_that_prints(package: &str) -> String {
    main_printing(&[aot_call(package, "got()")])
}

fn aot_lines(package: &str, rust: &str, calls: &[&str]) -> Vec<String> {
    let with_ctx: Vec<String> = calls.iter().map(|call| aot_call(package, call)).collect();
    let stdout = run_generated_crate(package, rust, &main_printing(&with_ctx));
    stdout.lines().map(|line| line.trim().to_owned()).collect()
}

fn run_shapes(label: &str, package: &str, source: &str, calls: &[&str], expected: &[&str]) {
    let expected = expected_lines(expected);
    assert_eq!(
        node_lines(label, source, calls),
        expected,
        "{label}: node --experimental-strip-types v26.13.1 must print the reference values"
    );
    let rust = rust_of(source);
    assert_eq!(
        aot_lines(package, &rust, calls),
        expected,
        "{label}: the generated crate must print the node values"
    );
}

fn assert_aborts_with(label: &str, package: &str, source: &str, node_value: &str, needle: &str) {
    assert_eq!(
        node_lines(label, source, &["got()"]),
        expected_lines(&[node_value]),
        "{label}: node --experimental-strip-types v26.13.1 prints {node_value} for this source"
    );
    let rust = rust_of(source);
    let output = run_generated_crate_output(package, &rust, &main_that_prints(package));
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

const INTEGRAL_FLOAT_CASE_SOURCE: &str = r"
export function f1(): number { const x: i64 = 1; switch (x) { case 0.5 + 0.5: return 7; default: return 0; } }
export function f2(): number { const x: i64 = 2; switch (x) { case 1 / 2 * 4: return 7; default: return 0; } }
export function f3(): number { const x: i64 = 1; switch (x) { case 2.5 - 1.5: return 7; default: return 0; } }
export function f4(): number { const x: u8 = 1; switch (x) { case 0.5 + 0.5: return 7; default: return 0; } }
export function f5(): number { const x: number = 1; switch (x) { case 0.5 + 0.5: return 7; default: return 0; } }
export function f6(): number { const x: f32 = 2; switch (x) { case 1 / 2 * 4: return 7; default: return 0; } }
export function f7(): number { const x: i64 = 1; switch (x) { case 2.5 - 1.5: return 1; case 1: return 2; default: return 0; } }
export function f8(): number { const x: i64 = 1; switch (x) { case 1: return 1; case 0.5 + 0.5: return 2; default: return 0; } }
export function f9(): number { const x: i64 = -1; switch (x) { case -0.5: return 7; default: return 0; } }
export function f10(): number { const x: i64 = 1; switch (x) { case 0 / 0: return 7; default: return 0; } }
export function f11(): number { const x: i64 = 1; switch (x) { case 1 / 0: return 7; default: return 0; } }
export function f12(): number { const x: i64 = 1; switch (x) { case 1.5: return 7; default: return 0; } }
export function f13(): number { const x: i64 = 1; switch (x) { case 0.5 + 0.5: return 7; case 1: return 8; default: return 0; } }
export function f14(): number { const x: i64 = 1; let s: number = 0; switch (x) { case 0.5 + 0.5: case 2: s = 2; break; default: s = 9; } return s; }
export function f15(): number { const x: i64 = 1; let s: number = 0; switch (x) { case 0.5 + 0.5: s = 1; case 2: s = s + 10; break; default: s = 9; } return s; }
export function f16(): number { const x: i64 = 2; let s: number = 0; switch (x) { case 0.5 + 0.5: case 2: s = 2; break; default: s = 9; } return s; }
export function f17(): number { const x: i64 = 3; let s: number = 0; switch (x) { case 0.5 + 0.5: case 2: s = 2; break; default: s = 9; } return s; }
export function f18(): number { const x: u8 = 1; switch (x) { case 1.5: return 7; default: return 0; } }
export function f19(): number { const x: number = 1.5; switch (x) { case 1.5: return 7; default: return 0; } }
export function f20(): number { const x: f32 = 1.5; switch (x) { case 1.5: return 7; default: return 0; } }
export function f21(): number { const x: number = 1; switch (x) { case 1.5: return 7; default: return 0; } }
";

#[test]
fn an_integral_float_switch_case_value_matches_the_integer_discriminant() {
    run_shapes(
        "rd39_intcase",
        "rd39_int",
        INTEGRAL_FLOAT_CASE_SOURCE,
        &[
            "f1", "f2", "f3", "f4", "f5", "f6", "f7", "f8", "f9", "f10", "f11", "f12", "f13",
            "f14", "f15", "f16", "f17", "f18", "f19", "f20", "f21",
        ],
        &[
            "7", "7", "7", "7", "7", "7", "1", "1", "0", "0", "0", "0", "7", "2", "11", "2", "9",
            "0", "7", "7", "0",
        ],
    );
}

#[test]
fn a_non_integral_float_switch_case_is_dropped_with_a_diagnostic_naming_the_value() {
    let out = compile(INTEGRAL_FLOAT_CASE_SOURCE);
    assert!(
        !out.has_errors(),
        "a never-matching float case must not be refused; got {:?}",
        out.diagnostics
    );
    for needle in ["-0.5", "NaN", "inf", "1.5"] {
        assert!(
            out.diagnostics
                .iter()
                .any(|d| d.code.as_str() == "P0006" && d.message.contains(needle)),
            "the dropped case {needle:?} must be reported as P0006 with its value; got {:?}",
            out.diagnostics
        );
    }
    let rust = out
        .rust_source
        .expect("the never-matching cases must still emit an artifact");
    for absent in ["-0.5 =>", "NaN =>", "inf =>", "1.5 =>"] {
        assert!(
            !rust.contains(absent),
            "a never-matching float pattern must not reach the generated match; got:\n{rust}"
        );
    }
    assert!(
        rust.contains("1 =>"),
        "the integral float arm must stay in the generated match; got:\n{rust}"
    );
}

const STRING_CASE_ON_INTEGER_SOURCE: &str = r#"
export function s1(): number { const x: i64 = 1; switch (x) { case "a": return 7; default: return 0; } }
export function s2(): number { const x: u8 = 1; switch (x) { case "a": return 7; default: return 0; } }
export function s3(): number { const x: number = 1; switch (x) { case "a": return 7; default: return 0; } }
export function s4(): number { const x: f32 = 1; switch (x) { case "a": return 7; default: return 0; } }
export function s5(): number { const x: string = "a"; switch (x) { case "a": return 7; case "a": return 8; default: return 0; } }
export function s6(): number { const x: string = "1"; switch (x) { case "1": return 7; case 1: return 8; default: return 0; } }
export function s7(): number { const x: i64 = 1; switch (x) { case "1": return 7; case 1: return 8; default: return 0; } }
"#;

#[test]
fn a_string_switch_case_on_an_integer_discriminant_never_reaches_the_generated_match() {
    run_shapes(
        "rd39_strcase",
        "rd39_str",
        STRING_CASE_ON_INTEGER_SOURCE,
        &["s1", "s2", "s3", "s4", "s5", "s6", "s7"],
        &["0", "0", "0", "0", "7", "7", "8"],
    );
    let out = compile(STRING_CASE_ON_INTEGER_SOURCE);
    assert!(
        !out.has_errors(),
        "a never-matching string case must not be refused; got {:?}",
        out.diagnostics
    );
    assert!(
        out.diagnostics
            .iter()
            .any(|d| d.code.as_str() == "P0006" && d.message.contains("\"a\"")),
        "the string case dropped from an integer discriminant must be reported with its value; \
         got {:?}",
        out.diagnostics
    );
    let rust = out
        .rust_source
        .expect("the never-matching string cases must still emit an artifact");
    assert!(
        !rust.contains("\"a\" =>"),
        "a string pattern must not reach an integer match; got:\n{rust}"
    );
    assert!(
        rust.contains("1 =>"),
        "the integer arm on the same discriminant must stay; got:\n{rust}"
    );
}

fn got_function(body: &str) -> String {
    format!("export function got(): number {{ {body} }}")
}

const WIDE_PRODUCT_LOCALS_I64: &str = "const x: u64 = 18446744073709551615; \
     const y: u64 = 18446744073709551615; const z: i64 = x * y; return z;";

const WIDE_PRODUCT_LOCALS_I8: &str = "const x: u64 = 18446744073709551615; \
     const y: u64 = 18446744073709551615; const z: i8 = x * y; return z;";

const WIDE_PRODUCT_ARRAY_SOURCE: &str = "export function got(): number { \
     const a: u64[] = [18446744073709551615]; const b: u64[] = [18446744073709551615]; \
     const z: i64 = a[0] * b[0]; return z; }";

const WIDE_PRODUCT_FIELD_SOURCE: &str = "class Box { x: u64 = 18446744073709551615; } \
     export function got(): number { const b = new Box(); const z: i64 = b.x * b.x; return z; }";

const WIDE_PRODUCT_ARGUMENTS_SOURCE: &str = "function mul(x: u64, y: u64): i64 { \
     const z: i64 = x * y; return z; } \
     export function got(): number { return mul(18446744073709551615, 18446744073709551615); }";

const WIDE_PRODUCT_U32_SOURCE: &str = "export function got(): number { \
     const x: u32 = 4294967295; const y: u32 = 4294967295; const z: i8 = x * y; return z; }";

const U64_MAX_PRODUCT_VALUE: &str = "3.402823669209385e+38";

#[test]
fn a_wide_unsigned_product_into_a_signed_sink_is_built_and_throws_a_range_error() {
    for (label, package, body) in [
        ("rd39_wide_i64", "rd39_wi64", WIDE_PRODUCT_LOCALS_I64),
        ("rd39_wide_i8", "rd39_wi8", WIDE_PRODUCT_LOCALS_I8),
    ] {
        assert_aborts_with(
            label,
            package,
            &got_function(body),
            U64_MAX_PRODUCT_VALUE,
            "RangeError",
        );
    }
}

#[test]
fn a_wide_unsigned_product_from_aggregate_operands_throws_a_range_error() {
    for (label, package, source, node_value) in [
        (
            "rd39_wide_array",
            "rd39_warr",
            WIDE_PRODUCT_ARRAY_SOURCE,
            U64_MAX_PRODUCT_VALUE,
        ),
        (
            "rd39_wide_field",
            "rd39_wfld",
            WIDE_PRODUCT_FIELD_SOURCE,
            U64_MAX_PRODUCT_VALUE,
        ),
        (
            "rd39_wide_args",
            "rd39_warg",
            WIDE_PRODUCT_ARGUMENTS_SOURCE,
            U64_MAX_PRODUCT_VALUE,
        ),
        (
            "rd39_wide_u32",
            "rd39_wu32",
            WIDE_PRODUCT_U32_SOURCE,
            "18446744065119617000",
        ),
    ] {
        assert_aborts_with(label, package, source, node_value, "RangeError");
    }
}

const WIDE_PRODUCT_IN_RANGE_SOURCE: &str = r"
export function v1(): number { const x: u64 = 3; const y: u64 = 4; const z: i64 = x * y; return z; }
export function v2(): number { const x: u64 = 2; const y: u64 = 3; const z: i64 = x + y; return z; }
export function v3(): number { const x: u64 = 5; const y: u64 = 7; const z: i64 = x - y; return z; }
export function v4(): number { const x: u32 = 1000; const y: u32 = 1000; const z: i64 = x * y; return z; }
export function v5(): number { const a: u64[] = [6]; const b: u64[] = [7]; const z: i64 = a[0] * b[0]; return z; }
export function v6(): number { const x: u64 = 1000000000000; const z: number = x * 2; return z; }
export function v7(): number { const x: u64 = 18446744073709551615; const z: i64 = x * 0; return z; }
";

#[test]
fn an_in_range_wide_product_still_reaches_its_sink() {
    run_shapes(
        "rd39_wide_range",
        "rd39_wrng",
        WIDE_PRODUCT_IN_RANGE_SOURCE,
        &["v1", "v2", "v3", "v4", "v5", "v6", "v7"],
        &["12", "5", "-2", "1000000", "42", "2000000000000", "0"],
    );
}

const MIXED_DIFFERENCE_SOURCE: &str = r"
export function w1(): number { const arr: u64[] = [5]; const z: i64 = arr[0] - 7; return z; }
export function w2(): number { const arr: u64[] = [9007199254740991]; const z: u64 = arr[0] - 7; return z; }
export function w3(): number { const x: i64 = 5; const y: i64 = -7; const z: u64 = x - y; return z; }
export function w4(): number { const arr: u64[] = [5]; const z: number = arr[0] - 7; return z; }
export function w5(): number { const x: u64 = 5; const z: i64 = x - 7; return z; }
export function w6(x: u64, y: u64): number { const z: i64 = x - y; return z; }
";

#[test]
fn a_mixed_signedness_difference_reaches_its_sink_without_an_f64_saturation() {
    run_shapes(
        "rd39_mixdiff",
        "rd39_mxdf",
        MIXED_DIFFERENCE_SOURCE,
        &[
            "w1",
            "w2",
            "w3",
            "w4",
            "w5",
            "w6(5, 7)",
            "w6(9007199254740991, 7)",
        ],
        &[
            "-2",
            "9007199254740984",
            "12",
            "-2",
            "-2",
            "-2",
            "9007199254740984",
        ],
    );
}

#[test]
fn an_unsigned_difference_into_an_unsigned_sink_still_throws_a_range_error() {
    assert_aborts_with(
        "rd39_mixdiff_u64",
        "rd39_mxdu",
        &got_function("const arr: u64[] = [5]; const z: u64 = arr[0] - 7; return z;"),
        "-2",
        "RangeError",
    );
    assert_aborts_with(
        "rd39_mixdiff_field",
        "rd39_mxdb",
        &format!(
            "class Box {{ x: u64 = 5; }}\n{}",
            got_function("const b = new Box(); const z: u64 = b.x - 7; return z;")
        ),
        "-2",
        "RangeError",
    );
    assert_aborts_with(
        "rd39_mixdiff_arg",
        "rd39_mxda",
        &format!(
            "function minus(x: u64): u64 {{ const z: u64 = x - 7; return z; }}\n{}",
            got_function("return minus(5);")
        ),
        "-2",
        "RangeError",
    );
}
