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
        "ts_aot_rd38_{}_{}_{}",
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

const FLOAT_OPERAND_SOURCE: &str = r"
function addFrac(a: number, b: number): i64 { return a + b; }
function subFrac(a: number, b: number): i64 { return a - b; }
function mulFrac(a: number, b: number): i64 { return a * b; }
function fracSelf(): i64 { const a: number = 1.5; const b: number = 0.5; return a + b; }
const gA: number = 1.5;
const gB: number = 0.5;
function arrSum(xs: number[]): i64 { return xs[0] + xs[1]; }
function arrStore(a: number, b: number): i64 { const xs: i64[] = [0]; const t: number = a + b; xs[0] = t; return xs[0]; }
function loopAcc(n: number): i64 { let acc: i64 = 0; for (let i = 0; i < n; i++) { acc = acc + n; } return acc; }
class P { x: number = 1.5; }
function fieldFrac(): i64 { const p = new P(); return p.x + 0.5; }
function id(x: i64): i64 { return x; }
function argFrac(a: number, b: number): i64 { return id(a + b); }
function ternFrac(f: boolean, a: number, b: number): i64 { return f ? a + b : a - b; }
function compFrac(a: number, b: number): i64 { let x: i64 = 0; x += a + b; return x; }
function compFloat(): i64 { let x: number = 1.5; x += 0.5; return x; }
function f32Add(a: f32, b: f32): i64 { return a + b; }
function mixedAdd(a: number, b: i64): i64 { return a + b; }
export function f1(): number { return addFrac(1.5, 0.5); }
export function f2(): number { return addFrac(0.5, 0.5); }
export function f3(): number { return addFrac(-0.5, -0.5); }
export function f4(): number { return subFrac(0.5, 1.5); }
export function f5(): number { return mulFrac(1.5, 2); }
export function f6(): number { return fracSelf(); }
export function f7(): number { return gA + gB; }
export function f8(): number { const xs: number[] = [1.5, 0.5]; return arrSum(xs); }
export function f9(): number { return arrStore(1.5, 0.5); }
export function f10(): number { return loopAcc(2); }
export function f11(): number { return fieldFrac(); }
export function f12(): number { return argFrac(1.5, 0.5); }
export function f13(): number { return ternFrac(true, 1.5, 0.5); }
export function f14(): number { return ternFrac(false, 1.5, 0.5); }
export function f15(): number { return compFrac(1.5, 0.5); }
export function f16(): number { return compFloat(); }
export function f17(): number { return f32Add(1.5, 0.5); }
export function f18(): number { return mixedAdd(1.5, 1); }
";

#[test]
fn float_operands_reach_an_integer_destination_through_the_f64_conversion() {
    run_shapes(
        "rd38_frac",
        "rd38_frac",
        FLOAT_OPERAND_SOURCE,
        &[
            "f1", "f2", "f3", "f4", "f5", "f6", "f7", "f8", "f9", "f10", "f11", "f12", "f13",
            "f14", "f15", "f16", "f17",
        ],
        &[
            "2", "1", "-1", "-1", "3", "2", "2", "2", "2", "4", "2", "2", "2", "1", "2", "2", "2",
        ],
    );
}

#[test]
fn a_mixed_int_float_operand_truncates_the_f64_sum_once_at_the_integer_destination() {
    assert_eq!(
        node_lines("rd38_frac_mixed", FLOAT_OPERAND_SOURCE, &["f18"]),
        expected_lines(&["2.5"]),
        "node evaluates the mixed sum in f64 and keeps the fraction"
    );
    let rust = rust_of(FLOAT_OPERAND_SOURCE);
    assert_eq!(
        aot_lines("rd38_fracmix", &rust, &["f18"]),
        expected_lines(&["2"]),
        "the i64 destination truncates the f64 sum once, exactly as the pre-wide-integer target did"
    );
}

const FLOAT_SPECIAL_SOURCE: &str = r"
function nanAdd(a: number): i64 { return a + 1; }
function infAdd(a: number): i64 { return a + 1; }
function negInfAdd(a: number): i64 { return a + 1; }
export function f1(): number { return nanAdd(0 / 0); }
export function f2(): number { return infAdd(1 / 0); }
export function f3(): number { return negInfAdd(-1 / 0); }
";

#[test]
fn a_non_finite_float_operand_converts_once_at_the_integer_sink() {
    assert_eq!(
        node_lines(
            "rd38_frac_special",
            FLOAT_SPECIAL_SOURCE,
            &["f1", "f2", "f3"]
        ),
        expected_lines(&["NaN", "Infinity", "-Infinity"]),
        "node computes the special values in the f64 domain"
    );
    let rust = rust_of(FLOAT_SPECIAL_SOURCE);
    assert_eq!(
        aot_lines("rd38_fracsp", &rust, &["f1", "f2", "f3"]),
        expected_lines(&["0", "9223372036854776000", "-9223372036854776000"]),
        "an i64 sink maps NaN to 0 and saturates both infinities, as the pre-wide-integer target did"
    );
}

const UNSIGNED_ARITHMETIC_SOURCE: &str = r"
function u64Sub(a: u64, b: u64): u64 { return a - b; }
function u8Sub(a: u8, b: u8): u8 { return a - b; }
function u64Add(a: u64, b: u64): u64 { return a + b; }
function u64Mul(a: u64, b: u64): u64 { return a * b; }
export function f1(): number { return u64Sub(5, 3); }
export function f2(): number { return u8Sub(10, 3); }
export function f3(): number { return u64Add(1, 2); }
export function f4(): number { return u64Mul(3, 4); }
";

#[test]
fn unsigned_integer_arithmetic_keeps_the_checked_sink() {
    run_shapes(
        "rd38_unsigned",
        "rd38_uns",
        UNSIGNED_ARITHMETIC_SOURCE,
        &["f1", "f2", "f3", "f4"],
        &["2", "7", "3", "12"],
    );
}

const U64_UNDERFLOW_SOURCE: &str = "function u64Sub(a: u64, b: u64): u64 { return a - b; } \
     export function got(): number { return u64Sub(3, 5); }";

const U8_UNDERFLOW_SOURCE: &str = "function u8Sub(a: u8, b: u8): u8 { return a - b; } \
     export function got(): number { return u8Sub(3, 10); }";

#[test]
fn unsigned_subtraction_underflow_throws_a_range_error_instead_of_panicking() {
    assert_aborts_with(
        "rd38_u64_underflow",
        "rd38_u64sub",
        U64_UNDERFLOW_SOURCE,
        "-2",
        "RangeError",
    );
    assert_aborts_with(
        "rd38_u8_underflow",
        "rd38_u8sub",
        U8_UNDERFLOW_SOURCE,
        "-7",
        "RangeError",
    );
}

const NEGATIVE_ZERO_COMPUTED_SOURCE: &str = r"
function storeI8(v: number): number { const a: i8[] = [0]; a[0] = -v; return a[0]; }
function storeI16(v: number): number { const a: i16[] = [0]; a[0] = -v; return a[0]; }
function storeI32(v: number): number { const a: i32[] = [0]; a[0] = -v; return a[0]; }
function storeI64(v: number): number { const a: i64[] = [0]; a[0] = -v; return a[0]; }
function storeU8(v: number): number { const a: u8[] = [0]; a[0] = -v; return a[0]; }
function storeU16(v: number): number { const a: u16[] = [0]; a[0] = -v; return a[0]; }
function storeU32(v: number): number { const a: u32[] = [0]; a[0] = -v; return a[0]; }
function storeU64(v: number): number { const a: u64[] = [0]; a[0] = -v; return a[0]; }
function productNeg(): number { const a: i32[] = [0]; const z: number = 0 * -1; a[0] = z; return a[0]; }
export function f1(): number { return storeI8(0); }
export function f2(): number { return storeI16(0); }
export function f3(): number { return storeI32(0); }
export function f4(): number { return storeI64(0); }
export function f5(): number { return storeU8(0); }
export function f6(): number { return storeU16(0); }
export function f7(): number { return storeU32(0); }
export function f8(): number { return storeU64(0); }
export function f9(): number { return productNeg(); }
";

const NEGATIVE_ZERO_LITERAL_SOURCE: &str = r"
function literalNeg(): number { const a: i32[] = [0]; a[0] = -0; return a[0]; }
function literalNegFloat(): number { const a: i32[] = [0]; a[0] = -0.0; return a[0]; }
function pushNegI32(): number { const a: i32[] = []; a.push(-0); return a[0]; }
function pushNegU8(): number { const a: u8[] = []; a.push(-0); return a[0]; }
export function f1(): number { return literalNeg(); }
export function f2(): number { return literalNegFloat(); }
export function f3(): number { return pushNegI32(); }
export function f4(): number { return pushNegU8(); }
";

#[test]
fn a_negative_zero_in_an_integer_array_element_is_never_silently_stored() {
    let calls = ["f1", "f2", "f3", "f4", "f5", "f6", "f7", "f8", "f9"];
    assert_eq!(
        node_lines(
            "rd38_negzero_computed",
            NEGATIVE_ZERO_COMPUTED_SOURCE,
            &calls
        ),
        expected_lines(&["0", "0", "0", "0", "0", "0", "0", "0", "0"]),
        "node stores -0 in the array and prints the zero value"
    );
    let rust = rust_of(NEGATIVE_ZERO_COMPUTED_SOURCE);
    let with_ctx: Vec<String> = calls
        .iter()
        .map(|call| aot_call("rd38_negzero_computed", call))
        .collect();
    let output =
        run_generated_crate_output("rd38_negzero_computed", &rust, &main_printing(&with_ctx));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success(),
        "an integer element cannot hold -0, so the store must abort instead of storing +0; stdout:\n{}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert!(
        stderr.contains("RangeError"),
        "the abort must name the sign loss; stderr:\n{stderr}"
    );

    assert_eq!(
        node_lines(
            "rd38_negzero_literal",
            NEGATIVE_ZERO_LITERAL_SOURCE,
            &["f1", "f2", "f3", "f4"]
        ),
        expected_lines(&["0", "0", "0", "0"]),
        "node stores -0 in the array and prints the zero value"
    );
    let out = compile(NEGATIVE_ZERO_LITERAL_SOURCE);
    let codes: Vec<&str> = out
        .diagnostics
        .errors()
        .map(|diagnostic| diagnostic.code.as_str())
        .collect();
    assert!(
        codes.contains(&"E0430"),
        "a provably negative zero store must be refused with E0430; got {codes:?} with \
         diagnostics {:?}",
        out.diagnostics
    );
    let joined = out
        .diagnostics
        .errors()
        .map(|diagnostic| diagnostic.message.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        joined.contains("negative zero"),
        "a provably negative zero store must be refused by a diagnostic that names negative zero; \
         got:\n{joined}"
    );
    assert!(
        out.rust_source.is_none(),
        "a refused source must not emit Rust; got:\n{:?}",
        out.rust_source
    );
}

const NEGATIVE_ZERO_RECIPROCAL_SOURCE: &str = "export function got(): number { \
     const a: i32[] = [0]; const v: number = 0; a[0] = -v; return 1 / a[0]; }";

#[test]
fn an_integer_element_has_no_signed_zero() {
    assert_eq!(
        node_lines(
            "rd38_negzero_recip",
            NEGATIVE_ZERO_RECIPROCAL_SOURCE,
            &["got()"]
        ),
        expected_lines(&["-Infinity"]),
        "node stores -0 in the array and keeps the sign in the reciprocal"
    );
    let rust = rust_of(NEGATIVE_ZERO_RECIPROCAL_SOURCE);
    let output = run_generated_crate_output("rd38_recip", &rust, &main_that_prints("rd38_recip"));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success(),
        "an integer element stores -0 as 0, so the crate must abort instead of answering +Infinity; \
         stdout:\n{}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert!(
        stderr.contains("RangeError"),
        "the abort must name the sign loss; stderr:\n{stderr}"
    );
}

const NAN_CASE_SOURCE: &str = r"
export function nanCase(x: number): number { switch (x) { case 0/0: return 1; default: return 0; } }
export function intCase(x: number): number { switch (x) { case 2 * 3: return 1; default: return 0; } }
";

#[test]
fn a_nan_switch_case_value_never_matches_and_emits_a_literal_false() {
    let rust = rust_of(NAN_CASE_SOURCE);
    assert!(
        !rust.contains("f64 :: NAN"),
        "a NaN case value must not emit a NaN comparison; got:\n{rust}"
    );
    assert!(
        rust.contains("if false"),
        "a NaN case value must fold to a literal false; got:\n{rust}"
    );
    assert_eq!(
        node_lines(
            "rd38_nancase",
            NAN_CASE_SOURCE,
            &["nanCase(NaN)", "nanCase(1)", "intCase(6)", "intCase(5)"]
        ),
        expected_lines(&["0", "0", "1", "0"]),
        "node matches the NaN case with nothing and keeps the rest of the folding"
    );
    assert_eq!(
        aot_lines(
            "rd38_nancase",
            &rust,
            &[
                "nanCase(f64::NAN)",
                "nanCase(1.0)",
                "intCase(6.0)",
                "intCase(5.0)"
            ]
        ),
        expected_lines(&["0", "0", "1", "0"]),
        "the generated crate must match node for a NaN case value"
    );
}

const NEVER_MATCHING_INTEGER_CASE_SOURCE: &str = "export function got(): number { \
     const x: i64 = 1; switch (x) { case 9223372036854775808: return 1; case 1: return 7; \
     default: return 0; } }";

const NEVER_MATCHING_FLOAT_CASE_SOURCE: &str = "export function got(): number { \
     const x: i64 = 1; switch (x) { case 1.5: return 1; case 1: return 7; default: return 0; } }";

#[test]
fn a_never_matching_switch_case_is_dropped_with_a_warning_instead_of_refused() {
    for (label, package, source) in [
        (
            "rd38_switch_big",
            "rd38_swbig",
            NEVER_MATCHING_INTEGER_CASE_SOURCE,
        ),
        (
            "rd38_switch_frac",
            "rd38_swfrac",
            NEVER_MATCHING_FLOAT_CASE_SOURCE,
        ),
    ] {
        assert_eq!(
            node_lines(label, source, &["got()"]),
            expected_lines(&["7"]),
            "{label}: node accepts the never-matching case"
        );
        let out = compile(source);
        assert!(
            !out.has_errors(),
            "{label}: a never-matching case must not be refused; got {:?}",
            out.diagnostics
        );
        let rust = out
            .rust_source
            .expect("the case must still emit an artifact");
        assert_eq!(
            aot_lines(package, &rust, &["got()"]),
            expected_lines(&["7"]),
            "{label}: the never-matching arm must be dropped and the remaining arm must match"
        );
    }
    let out = compile(NEVER_MATCHING_INTEGER_CASE_SOURCE);
    assert!(
        out.diagnostics
            .iter()
            .any(|d| d.code.as_str() == "P0006" && d.message.contains("9223372036854775808")),
        "the dropped integer case must be reported as P0006 with its value; got {:?}",
        out.diagnostics
    );
    let rust = out
        .rust_source
        .expect("the case must still emit an artifact");
    assert!(
        !rust.contains("9223372036854775808"),
        "the unrepresentable pattern literal must not reach the generated match; got:\n{rust}"
    );
    assert!(
        rust.contains("1 =>"),
        "the representable arm must stay in the generated match; got:\n{rust}"
    );
}

const UNSIGNED_RIGHT_SHIFT_SOURCE: &str = r"
function variable(a: number, b: number): number { return a >>> b; }
function i64Operand(x: i64, y: i64): number { return x >>> y; }
function u64Operand(x: u64, y: u64): number { return x >>> y; }
function f32Operand(x: f32, y: f32): number { return x >>> y; }
function id(x: number): number { return x; }
function* generator(a: number, b: number): Generator<number> { yield a >>> b; }
export function f1(): number { return -1 >>> 0; }
export function f2(): number { return -1 >>> 1; }
export function f3(): number { return 2147483648 >>> 0; }
export function f4(): number { return -2147483649 >>> 0; }
export function f5(): number { return 1 >>> 32; }
export function f6(): number { return 1 >>> 33; }
export function f7(): number { return 1.9 >>> 0; }
export function f8(): number { return (0 / 0) >>> 0; }
export function f9(): number { return (1 / 0) >>> 0; }
export function f10(): number { return (-1) >>> 0.9; }
export function f11(): number { return variable(-5, 1); }
export function f12(): number { let x: number = -8; x >>>= 2; return x; }
export function f13(): number { return i64Operand(-1, 1); }
export function f14(): number { return u64Operand(4294967295, 1); }
export function f15(): number { return f32Operand(-1, 1); }
export function f16(): number { const arr: number[] = [variable(-5, 1)]; return arr[0]; }
export function f17(): number { if ((variable(-5, 1)) > 0) { return variable(-5, 1); } return 0; }
export function f18(): number { return id(variable(-5, 1)); }
export function f19(): number { const f = (): number => variable(-5, 1); return f(); }
export function f20(): number { const it = generator(-5, 1); const first = it.next(); return first.value ?? -1; }
";

#[test]
fn unsigned_right_shift_matches_node_in_every_shape() {
    run_shapes(
        "rd38_usr",
        "rd38_usr",
        UNSIGNED_RIGHT_SHIFT_SOURCE,
        &[
            "f1", "f2", "f3", "f4", "f5", "f6", "f7", "f8", "f9", "f10", "f11", "f12", "f13",
            "f14", "f15", "f16", "f17", "f18", "f19", "f20",
        ],
        &[
            "4294967295",
            "2147483647",
            "2147483648",
            "2147483647",
            "1",
            "0",
            "1",
            "0",
            "0",
            "4294967295",
            "2147483645",
            "1073741822",
            "2147483647",
            "2147483647",
            "2147483647",
            "2147483645",
            "2147483645",
            "2147483645",
            "2147483645",
            "2147483645",
        ],
    );
}

const EXPONENTIATION_SOURCE: &str = r"
function variable(a: number, b: number): number { return a ** b; }
function i64Operand(x: i64, y: i64): number { return x ** y; }
function u64Operand(x: u64, y: u64): number { return x ** y; }
function f32Operand(x: f32, y: f32): number { return x ** y; }
function id(x: number): number { return x; }
export function f1(): number { return 2 ** 3; }
export function f2(): number { return 2 ** 0.5; }
export function f3(): number { return (-2) ** 3; }
export function f4(): number { return 2 ** 3 ** 2; }
export function f5(): number { return (2 ** 3) ** 2; }
export function f6(): number { return 0 ** 0; }
export function f7(): number { return (-2) ** 2; }
export function f8(): number { return (-8) ** (1 / 3); }
export function f9(): number { return 2 ** 53; }
export function f10(): number { return (-1) ** (1 / 0); }
export function f11(): number { return 1 ** (1 / 0); }
export function f12(): number { return (0 / 0) ** 0; }
export function f13(): number { return (1 / 0) ** 0; }
export function f14(): boolean { return 1 / ((-0) ** 3) < 0; }
export function f15(): number { return 2 ** -1075; }
export function f16(): number { return variable(3, 4); }
export function f17(): number { return i64Operand(2, 10); }
export function f18(): number { return u64Operand(2, 10); }
export function f19(): number { return f32Operand(3, 4); }
export function f20(): number { let x: number = 2; x **= 3; return x; }
export function f21(): number { const arr: number[] = [variable(2, 3)]; return arr[0]; }
export function f22(): number { if ((variable(2, 3)) > 1) { return variable(2, 3); } return 0; }
export function f23(): number { return id(variable(3, 4)); }
";

#[test]
fn exponentiation_matches_node_in_every_shape() {
    run_shapes(
        "rd38_exp",
        "rd38_exp",
        EXPONENTIATION_SOURCE,
        &[
            "f1", "f2", "f3", "f4", "f5", "f6", "f7", "f8", "f9", "f10", "f11", "f12", "f13",
            "f14", "f15", "f16", "f17", "f18", "f19", "f20", "f21", "f22", "f23",
        ],
        &[
            "8",
            "1.4142135623730951",
            "-8",
            "512",
            "64",
            "1",
            "4",
            "NaN",
            "9007199254740992",
            "NaN",
            "NaN",
            "1",
            "1",
            "true",
            "0",
            "81",
            "1024",
            "1024",
            "81",
            "8",
            "8",
            "8",
            "81",
        ],
    );
}

#[test]
fn a_power_only_program_imports_the_runtime() {
    let rust = rust_of("export function got(x: number, y: number): number { return x ** y; }");
    let flat: String = rust.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        flat.contains("usets_aot_runtime::*;"),
        "a program whose only runtime need is `**` must import the runtime helpers; got:\n{rust}"
    );
    ts_aot_test_support::check_generated_crate("rd38_pow_import", &rust);
}
