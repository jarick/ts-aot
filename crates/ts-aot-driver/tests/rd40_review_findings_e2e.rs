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
        "ts_aot_rd40_{}_{}_{}",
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

fn node_value(label: &str, source: &str, call: &str) -> f64 {
    let printed = node_lines(label, source, &[call]);
    printed[0]
        .parse::<f64>()
        .unwrap_or_else(|_| panic!("{label}: node must print a number, got `{}`", printed[0]))
}

fn preamble(body: &str) -> String {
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

fn main_printing(calls: &[String]) -> String {
    let mut body = String::new();
    for call in calls {
        let _ = writeln!(body, "    println!(\"{{}}\", {call});");
    }
    preamble(&body)
}

fn main_printing_bits(call: &str) -> String {
    preamble(&format!("    println!(\"{{}}\", ({call}).to_bits());\n"))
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

fn run_number_shapes(label: &str, package: &str, source: &str, calls: &[&str]) {
    let rust = rust_of(source);
    for call in calls {
        let expected = node_value(label, source, call);
        let stdout = run_generated_crate(
            package,
            &rust,
            &main_printing_bits(&aot_call(package, call)),
        );
        let bits: u64 = stdout
            .lines()
            .last()
            .unwrap_or_default()
            .trim()
            .parse()
            .unwrap_or_else(|_| panic!("{label}: the crate must print the f64 bits of {call}"));
        assert_eq!(
            bits,
            expected.to_bits(),
            "{label}: `{call}` must match node ({expected}), got {bits:#018x}"
        );
    }
}

fn assert_crate_aborts_with(
    label: &str,
    package: &str,
    source: &str,
    call: &str,
    node_printed: &str,
    needle: &str,
) {
    assert_eq!(
        node_lines(label, source, &[call]),
        expected_lines(&[node_printed]),
        "{label}: node --experimental-strip-types v26.13.1 prints {node_printed} here"
    );
    let rust = rust_of(source);
    let main = main_printing(&[aot_call(package, call)]);
    let output = run_generated_crate_output(package, &rust, &main);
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

fn assert_refused_with(label: &str, source: &str, code: &str, needle: &str) {
    let out = compile(source);
    let codes: Vec<&str> = out
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.as_str())
        .collect();
    assert!(
        codes.contains(&code),
        "{label}: expected a {code} diagnostic; got {:?}",
        out.diagnostics
    );
    let joined = out
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.message.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        joined.contains(needle),
        "{label}: expected the diagnostic to mention {needle:?}; got:\n{joined}"
    );
    assert!(
        out.rust_source.is_none(),
        "{label}: a refused source must not emit rust; got:\n{}",
        out.rust_source.unwrap_or_default()
    );
}

const NESTED_ARITHMETIC_SOURCE: &str = r"
export function u64Sink(): number { const arr: u64[] = [5]; const z: u64 = (arr[0] - 7) * 2; return z; }
export function i64Sink(): number { const arr: u64[] = [5]; const z: i64 = (arr[0] - 7) * 2; return z; }
export function u64Sum(): number { const arr: u64[] = [5]; const z: u64 = arr[0] - 7 + 10; return z; }
export function u64SumI64(): number { const arr: u64[] = [5]; const z: i64 = arr[0] - 7 + 10; return z; }
export function localI64(): number { const x: u64 = 5; const z: i64 = (x - 7) * 2; return z; }
export function nestedPlusOneI64(): number { const arr: u64[] = [5]; const z: i64 = ((arr[0] - 7) * 2) + 1; return z; }
export function fitsU64(): number { const arr: u64[] = [10]; const z: u64 = (arr[0] - 7) * 2; return z; }
export function u32I64(): number { const arr: u32[] = [5]; const z: i64 = (arr[0] - 7) * 2; return z; }
export function u32U32(): number { const arr: u32[] = [5]; const z: u32 = (arr[0] - 7) * 2; return z; }
export function i64Operands(): number { const x: i64 = 5; const z: i64 = (x - 7) * 2; return z; }
export function mixedI64(): number { const x: i64 = 5; const z: i64 = x - 7 + 10; return z; }
";

#[test]
fn a_nested_integer_expression_keeps_the_integer_path() {
    run_shapes(
        "rd40_nested_values",
        "rd40_nested",
        NESTED_ARITHMETIC_SOURCE,
        &[
            "i64Sink",
            "u64Sum",
            "u64SumI64",
            "localI64",
            "nestedPlusOneI64",
            "fitsU64",
            "u32I64",
            "i64Operands",
            "mixedI64",
        ],
        &["-4", "8", "8", "-4", "-3", "6", "-4", "-4", "8"],
    );
}

#[test]
fn a_nested_expression_that_leaves_the_unsigned_range_reports_a_range_error() {
    assert_crate_aborts_with(
        "rd40_u64_nested",
        "rd40_unested",
        NESTED_ARITHMETIC_SOURCE,
        "u64Sink",
        "-4",
        "RangeError",
    );
    assert_crate_aborts_with(
        "rd40_u32_nested",
        "rd40_u32nest",
        NESTED_ARITHMETIC_SOURCE,
        "u32U32",
        "-4",
        "RangeError",
    );
}

#[test]
fn a_nested_integer_expression_emits_the_wide_checked_form() {
    let rust = rust_of(NESTED_ARITHMETIC_SOURCE);
    let normalized: String = rust.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        normalized.contains(
            "__ts_aot_array_integer_element_from::<i64,i128>((((__ts_aot_array_read::<u64>(&(arr),0asi64))asi128)-((7)asi128))*((2)asi128))"
        ),
        "a nested integer expression must keep the exact i128 form, got:\n{rust}"
    );
    assert!(
        !normalized.contains("asf64)-7.0") && !normalized.contains("asf64)*2.0"),
        "the f64 fallback with its saturating `as` cast must not come back, got:\n{rust}"
    );
}

const WIDE_PRODUCT_SOURCE: &str = r"
export function localsU64(): u64 { let x: u64 = 18446744073709551615; let y: u64 = 18446744073709551615; let w: u64 = 18446744073709551615; return x * y * w; }
export function localsI64(): i64 { let x: u64 = 18446744073709551615; let y: u64 = 18446744073709551615; let w: u64 = 18446744073709551615; return x * y * w; }
export function localsNumber(): number { let x: u64 = 18446744073709551615; let y: u64 = 18446744073709551615; let w: u64 = 18446744073709551615; return x * y * w; }
export function arrayU64(): u64 { const a: u64[] = [18446744073709551615]; return a[0] * a[0] * a[0]; }
export function argsU64(a: u64, b: u64, d: u64): u64 { return a * b * d; }
export function callArgsU64(): u64 { return argsU64(18446744073709551615, 18446744073709551615, 18446744073709551615); }
export function ordinary(): u64 { let x: u64 = 2; let y: u64 = 3; let w: u64 = 4; return x * y * w; }
export function twoOperands(): u64 { let x: u64 = 4294967296; let y: u64 = 4294967296; return x * y; }
export function twoOperandsI64(): i64 { let x: u64 = 4294967296; let y: u64 = 2; return x * y; }
export function i64Triple(): i64 { let x: i64 = 3037000500; let y: i64 = 3037000500; let w: i64 = 2; return x * y * w; }
class Holder { x: u64 = 18446744073709551615; }
export function fieldU64(): u64 { const h = new Holder(); return h.x * h.x * h.x; }
";

#[test]
fn a_wide_product_beyond_the_domain_reports_a_range_error() {
    assert_crate_aborts_with(
        "rd40_wide_locals_u64",
        "rd40_wideu64",
        WIDE_PRODUCT_SOURCE,
        "localsU64",
        "6.277101735386681e+57",
        "RangeError",
    );
    assert_crate_aborts_with(
        "rd40_wide_locals_i64",
        "rd40_widei64",
        WIDE_PRODUCT_SOURCE,
        "localsI64",
        "6.277101735386681e+57",
        "RangeError",
    );
    assert_crate_aborts_with(
        "rd40_wide_array",
        "rd40_widearr",
        WIDE_PRODUCT_SOURCE,
        "arrayU64",
        "6.277101735386681e+57",
        "RangeError",
    );
    assert_crate_aborts_with(
        "rd40_wide_args",
        "rd40_widearg",
        WIDE_PRODUCT_SOURCE,
        "callArgsU64",
        "6.277101735386681e+57",
        "RangeError",
    );
    assert_crate_aborts_with(
        "rd40_wide_field",
        "rd40_widefld",
        WIDE_PRODUCT_SOURCE,
        "fieldU64",
        "6.277101735386681e+57",
        "RangeError",
    );
    assert_crate_aborts_with(
        "rd40_wide_i64_triple",
        "rd40_widei64t",
        WIDE_PRODUCT_SOURCE,
        "i64Triple",
        "18446744074000500000",
        "RangeError",
    );
}

#[test]
fn a_wide_product_into_number_uses_the_javascript_domain() {
    run_number_shapes(
        "rd40_wide_number",
        "rd40_widenum",
        WIDE_PRODUCT_SOURCE,
        &["localsNumber"],
    );
}

#[test]
fn ordinary_products_still_match_node() {
    run_shapes(
        "rd40_ordinary",
        "rd40_ord",
        WIDE_PRODUCT_SOURCE,
        &["ordinary"],
        &["24"],
    );
    assert_crate_aborts_with(
        "rd40_two_operands_u64",
        "rd40_twoop",
        WIDE_PRODUCT_SOURCE,
        "twoOperands",
        "18446744073709552000",
        "RangeError",
    );
    run_shapes(
        "rd40_two_operands_i64",
        "rd40_twoopi",
        WIDE_PRODUCT_SOURCE,
        &["twoOperandsI64"],
        &["8589934592"],
    );
}

#[test]
fn a_wide_product_emits_a_checked_wide_form_only_when_the_bound_needs_it() {
    let rust = rust_of(WIDE_PRODUCT_SOURCE);
    let normalized: String = rust.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        normalized.contains("checked_mul"),
        "a product that can leave the wide domain must be checked, got:\n{rust}"
    );
    assert!(
        normalized
            .contains("__ts_aot_array_integer_element_from::<u64,u128>(((x)asu128)*((y)asu128))"),
        "a two-operand u64 product fits u128 and must stay unchecked, got:\n{rust}"
    );
}

const ELEMENT_ARITHMETIC_SOURCE: &str = r"
export function addLiteralsI64(): number { const a: i64[] = [0]; a[0] = 2 + 3; return a[0]; }
export function addLiteralsI32(): number { const a: i32[] = [0]; a[0] = 2 + 3; return a[0]; }
export function addLiteralsU8(): number { const a: u8[] = [0]; a[0] = 2 + 3; return a[0]; }
export function addLocalI64(): number { const x: i64 = 5; const a: i64[] = [0]; a[0] = x + 1; return a[0]; }
export function addLocalI32(): number { const x: i32 = 5; const a: i32[] = [0]; a[0] = x + 1; return a[0]; }
export function mulLocalI64(): number { const x: i64 = 5; const a: i64[] = [0]; a[0] = x * 2; return a[0]; }
export function subLocalU8(): number { const x: u8 = 200; const a: u8[] = [0]; a[0] = x - 100; return a[0]; }
export function divEvenI64(): number { const x: i64 = 12; const a: i64[] = [0]; a[0] = x / 2; return a[0]; }
export function pushLiterals(): number { const a: i64[] = []; a.push(2 + 3); return a[0]; }
export function pushLocal(): number { const x: i64 = 5; const a: i64[] = []; a.push(x + 1); return a[0]; }
export function pushLocalU8(): number { const x: u8 = 5; const a: u8[] = []; a.push(x + 1); return a[0]; }
export function literalArrayI32(): number { const a: i32[] = [2 + 3]; return a[0]; }
export function compoundAddI64(): number { const x: i64 = 5; const a: i64[] = [0]; a[0] += x + 1; return a[0]; }
export function compoundDivEven(): number { const b: i64[] = [6]; b[0] /= 2; return b[0]; }
export function divOddI64(): number { const x: i64 = 5; const a: i64[] = [0]; a[0] = x / 2; return a[0]; }
export function divConstI64(): number { const a: i64[] = [0]; a[0] = 5 / 2; return a[0]; }
export function halfI64(): number { const a: i64[] = [0]; a[0] = 0.5; return a[0]; }
export function fromNumberI64(): number { const s: number[] = [1.5]; const a: i64[] = [0]; a[0] = s[0]; return a[0]; }
export function compoundDivOdd(): number { const b: i64[] = [6]; b[0] /= 4; return b[0]; }
export function pushHalfI64(): number { const a: i64[] = []; a.push(0.5); return a[0]; }
";

#[test]
fn an_integer_arithmetic_expression_reaches_an_integer_element_sink() {
    run_shapes(
        "rd40_element_values",
        "rd40_elem",
        ELEMENT_ARITHMETIC_SOURCE,
        &[
            "addLiteralsI64",
            "addLiteralsI32",
            "addLiteralsU8",
            "addLocalI64",
            "addLocalI32",
            "mulLocalI64",
            "subLocalU8",
            "divEvenI64",
            "pushLiterals",
            "pushLocal",
            "pushLocalU8",
            "literalArrayI32",
            "compoundAddI64",
            "compoundDivEven",
        ],
        &[
            "5", "5", "5", "6", "6", "10", "100", "6", "5", "6", "6", "5", "6", "3",
        ],
    );
}

#[test]
fn a_non_integral_arithmetic_result_still_aborts_at_the_element_sink() {
    assert_crate_aborts_with(
        "rd40_element_div_odd",
        "rd40_edivo",
        ELEMENT_ARITHMETIC_SOURCE,
        "divOddI64",
        "2.5",
        "RangeError",
    );
    assert_crate_aborts_with(
        "rd40_element_div_const",
        "rd40_edivc",
        ELEMENT_ARITHMETIC_SOURCE,
        "divConstI64",
        "2.5",
        "RangeError",
    );
    assert_crate_aborts_with(
        "rd40_element_half",
        "rd40_ehalf",
        ELEMENT_ARITHMETIC_SOURCE,
        "halfI64",
        "0.5",
        "RangeError",
    );
    assert_crate_aborts_with(
        "rd40_element_from_number",
        "rd40_efromn",
        ELEMENT_ARITHMETIC_SOURCE,
        "fromNumberI64",
        "1.5",
        "RangeError",
    );
    assert_crate_aborts_with(
        "rd40_element_compound_div",
        "rd40_ecdiv",
        ELEMENT_ARITHMETIC_SOURCE,
        "compoundDivOdd",
        "1.5",
        "RangeError",
    );
    assert_crate_aborts_with(
        "rd40_element_push_half",
        "rd40_epush",
        ELEMENT_ARITHMETIC_SOURCE,
        "pushHalfI64",
        "0.5",
        "RangeError",
    );
}

#[test]
fn genuinely_unsound_element_stores_stay_refused() {
    assert_refused_with(
        "rd40_refuse_local_i64_into_i32",
        "export function got(): number { let v = 5; const b: i32[] = [0]; b[0] = v; return b[0]; }",
        "E0430",
        "integer",
    );
    assert_refused_with(
        "rd40_refuse_negative_u8",
        "export function got(): number { const b: u8[] = [0]; b[0] = -3; return b[0]; }",
        "E0430",
        "integer",
    );
    assert_refused_with(
        "rd40_refuse_push_u8_300",
        "export function got(): number { const b: u8[] = [0]; b.push(300); return b[1]; }",
        "E0430",
        "integer",
    );
    assert_refused_with(
        "rd40_refuse_compound_i8_128",
        "export function got(): number { const b: i8[] = [0]; b[0] += 128; return b[0]; }",
        "E0430",
        "integer",
    );
}

const NUMBER_CONSTANT_SOURCE: &str = r"
export function bareNan(): number { const x: number = NaN; return x; }
export function bareInfinity(): number { const x: number = Infinity; return x; }
export function bareNegInfinity(): number { const x: number = -Infinity; return x; }
export function namespaceNan(): number { return Number.NaN; }
export function namespacePositive(): number { return Number.POSITIVE_INFINITY; }
export function namespaceNegative(): number { return Number.NEGATIVE_INFINITY; }
export function arithmeticNan(): number { return NaN + 1; }
export function arithmeticInfinity(): number { return Infinity - Infinity; }
export function reciprocal(): number { return 1 / 0; }
export function shadowedLocal(): number { const NaN = 5; return NaN; }
export function shadowedInfinityLocal(): number { const Infinity = 5; return Infinity; }
export function isNanOfNan(): boolean { return isNaN(NaN); }
export function isNanOfInfinity(): boolean { return isNaN(Infinity); }
export function isNanOfNumber(): boolean { return isNaN(42); }
export function isNanOfSum(): boolean { return isNaN(NaN + 1); }
";

const SHADOWING_SOURCE: &str = r"
const NaN = 5;
let Infinity = 3;
export function shadowedLocal(): number { const NaN = 5; return NaN; }
export function shadowedInfinityLocal(): number { const Infinity = 5; return Infinity; }
export function shadowedGlobal(): number { return NaN; }
export function shadowedGlobalInfinity(): number { return Infinity + 1; }
";

#[test]
fn the_number_constants_match_node() {
    run_number_shapes(
        "rd40_number_constants",
        "rd40_nums",
        NUMBER_CONSTANT_SOURCE,
        &[
            "bareNan",
            "bareInfinity",
            "bareNegInfinity",
            "namespaceNan",
            "namespacePositive",
            "namespaceNegative",
            "arithmeticNan",
            "arithmeticInfinity",
            "reciprocal",
        ],
    );
}

#[test]
fn the_number_constants_emit_rust_constants() {
    let rust = rust_of(NUMBER_CONSTANT_SOURCE);
    let normalized: String = rust.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        normalized.contains("letx:f64=f64::NAN;"),
        "a bare NaN must emit f64::NAN, got:\n{rust}"
    );
    assert!(
        normalized.contains("letx:f64=f64::INFINITY;"),
        "a bare Infinity must emit f64::INFINITY, got:\n{rust}"
    );
    assert!(
        normalized.contains("letx:f64=-(f64::INFINITY);"),
        "-Infinity must emit f64::NEG_INFINITY as a negation, got:\n{rust}"
    );
    assert!(
        !normalized.contains("=NaN;") && !normalized.contains("=Infinity;"),
        "a bare NaN/Infinity identifier must never reach the generated Rust, got:\n{rust}"
    );
}

#[test]
fn the_nan_predicate_matches_node() {
    run_shapes(
        "rd40_isnan",
        "rd40_isnan",
        NUMBER_CONSTANT_SOURCE,
        &[
            "isNanOfNan",
            "isNanOfInfinity",
            "isNanOfNumber",
            "isNanOfSum",
        ],
        &["true", "false", "false", "true"],
    );
}

#[test]
fn a_user_binding_named_nan_or_infinity_still_wins() {
    run_shapes(
        "rd40_shadowing",
        "rd40_shadow",
        SHADOWING_SOURCE,
        &[
            "shadowedLocal",
            "shadowedInfinityLocal",
            "shadowedGlobal",
            "shadowedGlobalInfinity",
        ],
        &["5", "5", "5", "4"],
    );
}

#[test]
fn an_unsupported_number_member_is_refused_by_name() {
    assert_refused_with(
        "rd40_number_max_safe",
        "export function got(): number { return Number.MAX_SAFE_INTEGER; }",
        "E0406",
        "MAX_SAFE_INTEGER",
    );
}
