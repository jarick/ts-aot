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

fn normalized(rust: &str) -> String {
    rust.chars().filter(|c| !c.is_whitespace()).collect()
}

fn node_lines(label: &str, source: &str, calls: &[&str]) -> Vec<String> {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_rd41_{}_{}_{}",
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

fn aot_lines(package: &str, rust: &str, calls: &[&str]) -> Vec<String> {
    let with_ctx: Vec<String> = calls.iter().map(|call| aot_call(package, call)).collect();
    let stdout = run_generated_crate(package, rust, &main_printing(&with_ctx));
    stdout.lines().map(|line| line.trim().to_owned()).collect()
}

fn run_shapes(label: &str, package: &str, source: &str, calls: &[&str], expected: &[&str]) {
    let expected: Vec<String> = expected.iter().map(|value| (*value).to_owned()).collect();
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
        vec![node_printed.to_owned()],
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

const IS_NAN_LITERAL_SOURCE: &str = r"
export function litLetter(): boolean { return isNaN('a'); }
export function litEmpty(): boolean { return isNaN(''); }
export function litTwelve(): boolean { return isNaN('12'); }
export function litOneA(): boolean { return isNaN('1a'); }
export function litPadded(): boolean { return isNaN('  12  '); }
export function litHex(): boolean { return isNaN('0x10'); }
export function litBinary(): boolean { return isNaN('0b101'); }
export function litOctal(): boolean { return isNaN('0o17'); }
export function litInfinityWord(): boolean { return isNaN('Infinity'); }
export function litNegInfinityWord(): boolean { return isNaN('-Infinity'); }
export function litPlusOne(): boolean { return isNaN('+1'); }
export function litDotFive(): boolean { return isNaN('.5'); }
export function litFiveDot(): boolean { return isNaN('5.'); }
export function litExponent(): boolean { return isNaN('1e3'); }
export function litBareExponent(): boolean { return isNaN('1e'); }
export function litNanWord(): boolean { return isNaN('nan'); }
export function litTrue(): boolean { return isNaN(true); }
export function litFalse(): boolean { return isNaN(false); }
export function litNull(): boolean { return isNaN(null); }
export function litUndefined(): boolean { return isNaN(undefined); }
export function litZero(): boolean { return isNaN(0); }
export function litFraction(): boolean { return isNaN(1.5); }
export function litNan(): boolean { return isNaN(NaN); }
export function litInfinity(): boolean { return isNaN(Infinity); }
export function litNegInfinity(): boolean { return isNaN(-Infinity); }
export function litNamespaceNan(): boolean { return isNaN(Number.NaN); }
export function litNamespaceInfinity(): boolean { return isNaN(Number.POSITIVE_INFINITY); }
";

const IS_NAN_LITERAL_EXPECTED: &[&str] = &[
    "true", "false", "false", "true", "false", "false", "false", "false", "false", "false",
    "false", "false", "false", "false", "true", "true", "false", "false", "false", "true", "false",
    "false", "true", "false", "false", "true", "false",
];

const IS_NAN_LITERAL_CALLS: &[&str] = &[
    "litLetter",
    "litEmpty",
    "litTwelve",
    "litOneA",
    "litPadded",
    "litHex",
    "litBinary",
    "litOctal",
    "litInfinityWord",
    "litNegInfinityWord",
    "litPlusOne",
    "litDotFive",
    "litFiveDot",
    "litExponent",
    "litBareExponent",
    "litNanWord",
    "litTrue",
    "litFalse",
    "litNull",
    "litUndefined",
    "litZero",
    "litFraction",
    "litNan",
    "litInfinity",
    "litNegInfinity",
    "litNamespaceNan",
    "litNamespaceInfinity",
];

#[test]
fn a_literal_is_nan_argument_folds_through_to_number() {
    run_shapes(
        "rd41_isnan_literals",
        "rd41_isnan_lit",
        IS_NAN_LITERAL_SOURCE,
        IS_NAN_LITERAL_CALLS,
        IS_NAN_LITERAL_EXPECTED,
    );
}

#[test]
fn a_literal_is_nan_argument_never_reaches_the_string_runtime() {
    let rust = rust_of(IS_NAN_LITERAL_SOURCE);
    let flat = normalized(&rust);
    assert!(
        !flat.contains("JsString::from"),
        "a literal isNaN argument must be folded, not lowered as a string, got:\n{rust}"
    );
    assert!(
        !flat.contains("=()"),
        "a null/undefined literal isNaN argument must never be emitted as a unit value, got:\n{rust}"
    );
    assert!(
        flat.contains("returntrue;") && flat.contains("returnfalse;"),
        "the folded predicate must be a boolean literal, got:\n{rust}"
    );
}

const IS_NAN_DYNAMIC_SOURCE: &str = r"
let g: number = 0;
class Box { v: number = NaN; }
function id(x: number): number { return x; }
function nanValue(): number { return NaN; }
export function ofLocal(): boolean { const x: number = NaN; return isNaN(x); }
export function ofInferredLocal(): boolean { const x = NaN; return isNaN(x); }
export function ofParam(x: number): boolean { return isNaN(x); }
export function ofGlobalFinite(): boolean { return isNaN(g); }
export function ofGlobalAssigned(): boolean { g = NaN; return isNaN(g); }
export function ofField(): boolean { const b = new Box(); return isNaN(b.v); }
export function ofElement(): boolean { const a: number[] = [NaN]; return isNaN(a[0]); }
export function ofCall(): boolean { return isNaN(nanValue()); }
export function ofCallFinite(): boolean { return isNaN(id(1)); }
export function ofSum(): boolean { return isNaN(NaN + 1); }
export function ofSumInfinity(): boolean { return isNaN(Infinity - Infinity); }
export function ofIntegerLocal(): boolean { const k: i64 = 7; return isNaN(k); }
export function ofIntegerParam(v: u8): boolean { return isNaN(v); }
export function ofNumberParam(v: number): boolean { return isNaN(v); }
export function ofF32Param(v: f32): boolean { return isNaN(v); }
";

#[test]
fn a_numeric_is_nan_argument_keeps_the_ieee_check() {
    run_shapes(
        "rd41_isnan_dynamic",
        "rd41_isnan_dyn",
        IS_NAN_DYNAMIC_SOURCE,
        &[
            "ofLocal",
            "ofInferredLocal",
            "ofParam(1.0)",
            "ofParam(0.0)",
            "ofGlobalFinite",
            "ofGlobalAssigned",
            "ofField",
            "ofElement",
            "ofCall",
            "ofCallFinite",
            "ofSum",
            "ofSumInfinity",
            "ofIntegerLocal",
            "ofIntegerParam(3)",
            "ofNumberParam(1.0)",
            "ofF32Param(1.5)",
        ],
        &[
            "true", "true", "false", "false", "false", "true", "true", "true", "true", "false",
            "true", "true", "false", "false", "false", "false",
        ],
    );
}

#[test]
fn a_dynamic_non_number_is_nan_argument_is_refused() {
    assert_refused_with(
        "rd41_isnan_string_local",
        "export function f(): boolean { const s: string = 'a'; return isNaN(s); }",
        "E0406",
        "isNaN argument must be a number",
    );
    assert_refused_with(
        "rd41_isnan_string_param",
        "export function f(s: string): boolean { return isNaN(s); }",
        "E0406",
        "isNaN argument must be a number",
    );
    assert_refused_with(
        "rd41_isnan_string_field",
        "class C { s: string = 'a'; } export function f(): boolean { const c = new C(); return isNaN(c.s); }",
        "E0406",
        "isNaN argument must be a number",
    );
    assert_refused_with(
        "rd41_isnan_string_concat",
        "export function f(): boolean { return isNaN('a' + 'b'); }",
        "E0406",
        "isNaN argument must be a number",
    );
    assert_refused_with(
        "rd41_isnan_bool_local",
        "export function f(): boolean { const b: boolean = true; return isNaN(b); }",
        "E0406",
        "isNaN argument must be a number",
    );
    assert_refused_with(
        "rd41_isnan_no_argument",
        "export function f(): boolean { return isNaN(); }",
        "E0406",
        "isNaN requires exactly 1 argument",
    );
    assert_refused_with(
        "rd41_isnan_two_arguments",
        "export function f(): boolean { return isNaN(1, 2); }",
        "E0406",
        "isNaN requires exactly 1 argument",
    );
}

#[test]
fn a_user_binding_named_is_nan_still_wins() {
    run_shapes(
        "rd41_isnan_shadow",
        "rd41_isnan_shadow",
        r"
function isNaN(v: number): boolean { return v > 0; }
export function userBinding(): boolean { return isNaN(1); }
export function userBindingNegative(): boolean { return isNaN(-1); }
",
        &["userBinding", "userBindingNegative"],
        &["true", "false"],
    );
}

const CONSTANT_INTEGER_SINK_SOURCE: &str = r"
export function fitsU8(): number { const a: u8[] = [0]; a[0] = 2 + 3; return a[0]; }
export function fitsI8(): number { const a: i8[] = [0]; a[0] = 2 - 3; return a[0]; }
export function fitsI64(): number { const a: i64[] = [0]; a[0] = 2 - 3; return a[0]; }
export function fitsI32(): number { const a: i32[] = [0]; a[0] = 2 - 3; return a[0]; }
export function subU8(): number { const a: u8[] = [0]; a[0] = 2 - 3; return a[0]; }
export function subU32(): number { const a: u32[] = [0]; a[0] = 2 - 3; return a[0]; }
export function sumU8(): number { const a: u8[] = [0]; a[0] = 200 + 100; return a[0]; }
export function mulI8(): number { const a: i8[] = [0]; a[0] = 3 * 400; return a[0]; }
export function divU8(): number { const a: u8[] = [0]; a[0] = 7 / 2; return a[0]; }
export function scalarU8(): number { const z: u8 = 200 + 100; return z; }
export function scalarU64(): number { const z: u64 = 2 - 3; return z; }
";

#[test]
fn a_constant_integer_expression_that_fits_its_sink_is_unchanged() {
    run_shapes(
        "rd41_const_sink_fits",
        "rd41_const_fits",
        CONSTANT_INTEGER_SINK_SOURCE,
        &["fitsU8", "fitsI8", "fitsI64", "fitsI32"],
        &["5", "-1", "-1", "-1"],
    );
}

#[test]
fn a_constant_integer_expression_outside_its_sink_reports_a_range_error() {
    assert_crate_aborts_with(
        "rd41_const_sink_sub_u8",
        "rd41_const_subu8",
        CONSTANT_INTEGER_SINK_SOURCE,
        "subU8",
        "-1",
        "RangeError",
    );
    assert_crate_aborts_with(
        "rd41_const_sink_sub_u32",
        "rd41_const_subu32",
        CONSTANT_INTEGER_SINK_SOURCE,
        "subU32",
        "-1",
        "RangeError",
    );
    assert_crate_aborts_with(
        "rd41_const_sink_sum_u8",
        "rd41_const_sumu8",
        CONSTANT_INTEGER_SINK_SOURCE,
        "sumU8",
        "300",
        "RangeError",
    );
    assert_crate_aborts_with(
        "rd41_const_sink_mul_i8",
        "rd41_const_muli8",
        CONSTANT_INTEGER_SINK_SOURCE,
        "mulI8",
        "1200",
        "RangeError",
    );
    assert_crate_aborts_with(
        "rd41_const_sink_div_u8",
        "rd41_const_divu8",
        CONSTANT_INTEGER_SINK_SOURCE,
        "divU8",
        "3.5",
        "RangeError",
    );
    assert_crate_aborts_with(
        "rd41_const_scalar_u8",
        "rd41_const_scalu8",
        CONSTANT_INTEGER_SINK_SOURCE,
        "scalarU8",
        "300",
        "RangeError",
    );
    assert_crate_aborts_with(
        "rd41_const_scalar_u64",
        "rd41_const_scalu64",
        CONSTANT_INTEGER_SINK_SOURCE,
        "scalarU64",
        "-1",
        "RangeError",
    );
}

#[test]
fn a_constant_integer_expression_is_converted_in_the_wide_domain() {
    let rust =
        rust_of("export function f(): number { const a: u8[] = [0]; a[0] = 2 - 3; return a[0]; }");
    let flat = normalized(&rust);
    assert!(
        flat.contains("__ts_aot_array_integer_element_from::<u8,i128>"),
        "a constant that leaves the element range must go through the wide conversion, got:\n{rust}"
    );
    assert!(
        !flat.contains("=2-3;"),
        "a constant integer expression must never be emitted in the destination's narrow type, \
         got:\n{rust}"
    );
    let scalar = rust_of("export function f(): number { const z: u8 = 200 + 100; return z; }");
    let scalar_normalized = normalized(&scalar);
    assert!(
        scalar_normalized.contains("__ts_aot_array_integer_element_from::<u8,i128>"),
        "a scalar constant that leaves the declared range must go through the wide conversion, \
         got:\n{scalar}"
    );
}

const UNSIGNED_NEGATION_SOURCE: &str = r"
export function negU8(): number { const x: u8 = 5; const z: i64 = -x; return z; }
export function negU8I32(): number { const x: u8 = 5; const z: i32 = -x; return z; }
export function negU8Number(): number { const x: u8 = 5; const z: number = -x; return z; }
export function negU16(): number { const x: u16 = 5; const z: i64 = -x; return z; }
export function negU16I32(): number { const x: u16 = 5; const z: i32 = -x; return z; }
export function negU32(): number { const x: u32 = 5; const z: i64 = -x; return z; }
export function negU32F64(): number { const x: u32 = 5; const z: f64 = -x; return z; }
export function negU64(): number { const x: u64 = 5; const z: i64 = -x; return z; }
export function negU64I32(): number { const x: u64 = 5; const z: i32 = -x; return z; }
export function negU64Number(): number { const x: u64 = 5; const z: number = -x; return z; }
export function negU64F64(): number { const x: u64 = 5; const z: f64 = -x; return z; }
export function negU8F32(): number { const x: u8 = 5; const z: f32 = -x; return z; }
export function negProduct(): number { const x: u8 = 5; const y: u8 = 6; const z: i64 = -(x * y); return z; }
export function negInsideSum(): number { const x: u64 = 5; const z: i64 = -x + 10; return z; }
export function negInsideProduct(): number { const x: u32 = 5; const z: i64 = -x * 3; return z; }
export function negElement(): number { const a: u64[] = [5]; const z: i64 = -a[0]; return z; }
export function negField(): number { const c = new Holder(); const z: i64 = -c.v; return z; }
class Holder { v: u64 = 5; }
export function negParam(x: u64): i64 { return -x; }
export function negSigned(): number { const x: i64 = 5; const z: i64 = -x + 10; return z; }
export function negSignedI32(): number { const x: i32 = 5; const z: i32 = -x; return z; }
export function negSignedNumber(): number { const x: number = 5; const z: number = -x; return z; }
";

#[test]
fn negating_an_unsigned_operand_matches_node() {
    run_shapes(
        "rd41_unsigned_negation",
        "rd41_uneg",
        UNSIGNED_NEGATION_SOURCE,
        &[
            "negU8",
            "negU8I32",
            "negU8Number",
            "negU16",
            "negU16I32",
            "negU32",
            "negU32F64",
            "negU64",
            "negU64I32",
            "negU64Number",
            "negU64F64",
            "negU8F32",
            "negProduct",
            "negInsideSum",
            "negInsideProduct",
            "negElement",
            "negField",
            "negParam(5)",
            "negSigned",
            "negSignedI32",
            "negSignedNumber",
        ],
        &[
            "-5", "-5", "-5", "-5", "-5", "-5", "-5", "-5", "-5", "-5", "-5", "-5", "-30", "5",
            "-15", "-5", "-5", "-5", "5", "-5", "-5",
        ],
    );
}

#[test]
fn negating_an_unsigned_operand_uses_a_signed_wide_domain() {
    let rust = rust_of(UNSIGNED_NEGATION_SOURCE);
    let flat = normalized(&rust);
    assert!(
        flat.contains("__ts_aot_array_integer_element_from::<i64,i128>(-((x)asi128))"),
        "a plain unsigned negation must widen to i128 before negating, got:\n{rust}"
    );
    assert!(
        flat.contains("(-((x)asi128))asf64"),
        "a float target must negate the widened value, got:\n{rust}"
    );
    let single =
        rust_of("export function f(): number { const x: u64 = 5; const z: i64 = -x; return z; }");
    assert!(
        !normalized(&single).contains("-(x)"),
        "a unary minus must never be applied in an unsigned operand's own type, got:\n{single}"
    );
}

#[test]
fn negating_an_unsigned_operand_outside_the_signed_range_reports_a_range_error() {
    assert_crate_aborts_with(
        "rd41_unsigned_negation_overflow",
        "rd41_uneg_of",
        "export function f(): number { const x: u64 = 18446744073709551615; const z: i64 = -x; return z; }",
        "f",
        "-18446744073709552000",
        "RangeError",
    );
}

const ARRAY_COERCION_SOURCE: &str = r"
export function u8ToNumber(): number { const a: u8[] = [255]; const b: number[] = a; return b[0]; }
export function i8ToNumber(): number { const a: i8[] = [-128]; const b: number[] = a; return b[0]; }
export function u16ToNumber(): number { const a: u16[] = [65535]; const b: number[] = a; return b[0]; }
export function i16ToNumber(): number { const a: i16[] = [-32768]; const b: number[] = a; return b[0]; }
export function u32ToNumber(): number { const a: u32[] = [7]; const b: number[] = a; return b[0]; }
export function i32ToNumber(): number { const a: i32[] = [-7]; const b: number[] = a; return b[0]; }
export function u64ToNumber(): number { const a: u64[] = [1, 2]; const b: number[] = a; return b[0] + b[1]; }
export function i64ToNumber(): number { const a: i64[] = [-1, 2]; const b: number[] = a; return b[0] + b[1]; }
export function i16ToF32(): number { const a: i16[] = [-300]; const b: f32[] = a; return b[0]; }
export function u16ToF32(): number { const a: u16[] = [65535]; const b: f32[] = a; return b[0]; }
export function f32ToNumber(): number { const a: f32[] = [1.5]; const b: number[] = a; return b[0]; }
export function f32ToI64(): number { const a: f32[] = [2]; const b: i64[] = a; return b[0]; }
export function f32ToU64(): number { const a: f32[] = [2]; const b: u64[] = a; return b[0]; }
export function numberToI64(): number { const a: number[] = [2]; const b: i64[] = a; return b[0]; }
";

#[test]
fn a_numeric_array_coercion_matches_node() {
    run_shapes(
        "rd41_array_coercion",
        "rd41_arrco",
        ARRAY_COERCION_SOURCE,
        &[
            "u8ToNumber",
            "i8ToNumber",
            "u16ToNumber",
            "i16ToNumber",
            "u32ToNumber",
            "i32ToNumber",
            "u64ToNumber",
            "i64ToNumber",
            "i16ToF32",
            "u16ToF32",
            "f32ToNumber",
            "f32ToI64",
            "f32ToU64",
            "numberToI64",
        ],
        &[
            "255", "-128", "65535", "-32768", "7", "-7", "3", "1", "-300", "65535", "1.5", "2",
            "2", "2",
        ],
    );
}

#[test]
fn a_lossy_numeric_array_coercion_stays_refused() {
    assert_refused_with(
        "rd41_refuse_u64_i64",
        "export function f(): number { const a: u64[] = [1]; const b: i64[] = a; return b[0]; }",
        "E0430",
        "element type",
    );
    assert_refused_with(
        "rd41_refuse_i8_u16",
        "export function f(): number { const a: i8[] = [1]; const b: u16[] = a; return b[0]; }",
        "E0430",
        "element type",
    );
    assert_refused_with(
        "rd41_refuse_i64_u64",
        "export function f(): number { const a: i64[] = [1]; const b: u64[] = a; return b[0]; }",
        "E0430",
        "element type",
    );
    assert_refused_with(
        "rd41_refuse_number_f32",
        "export function f(): number { const a: number[] = [0.1]; const b: f32[] = a; return b[0]; }",
        "E0430",
        "element type",
    );
    assert_refused_with(
        "rd41_refuse_u32_f32",
        "export function f(): number { const a: u32[] = [1]; const b: f32[] = a; return b[0]; }",
        "E0430",
        "element type",
    );
    assert_refused_with(
        "rd41_refuse_i32_f32",
        "export function f(): number { const a: i32[] = [1]; const b: f32[] = a; return b[0]; }",
        "E0430",
        "element type",
    );
    assert_refused_with(
        "rd41_refuse_u64_f32",
        "export function f(): number { const a: u64[] = [1]; const b: f32[] = a; return b[0]; }",
        "E0430",
        "element type",
    );
}

const ARRAY_COERCION_POSITION_SOURCE: &str = r"
function takesNumber(x: number[]): number { return x[0]; }
function takesInteger(x: i64[]): number { return x[0]; }
function returnsNumber(): number[] { const a: u64[] = [4]; return a; }
function returnsInteger(): i64[] { const a: number[] = [10]; return a; }
export function declaratorPosition(): number { const a: u64[] = [1]; const b: number[] = a; return b[0]; }
export function argumentPosition(): number { const a: u64[] = [2]; return takesNumber(a); }
export function argumentF32Position(): number { const a: f32[] = [11]; return takesInteger(a); }
export function returnPosition(): number { return returnsNumber()[0]; }
export function returnI64Position(): number { return returnsInteger()[0]; }
export function assertionPosition(): number { const a: u64[] = [3]; const b = a as number[]; return b[0]; }
export function ternaryPosition(flag: boolean): number { const a: u64[] = [5]; const b: u64[] = [6]; const c: number[] = flag ? a : b; return c[0]; }
export function arrayLiteralPosition(): number { const a: u64[] = [7]; const g: number[][] = [a]; return g[0][0]; }
export function elementStorePosition(): number { const b: number[] = [0]; const a: u64[] = [8]; b[0] = a[0]; return b[0]; }
export function elementPushPosition(): number { const b: number[] = []; const a: u64[] = [9]; b.push(a[0]); return b[0]; }
";

#[test]
fn a_numeric_array_coercion_matches_node_in_every_position() {
    run_shapes(
        "rd41_array_positions",
        "rd41_arrpos",
        ARRAY_COERCION_POSITION_SOURCE,
        &[
            "declaratorPosition",
            "argumentPosition",
            "argumentF32Position",
            "returnPosition",
            "returnI64Position",
            "assertionPosition",
            "ternaryPosition(true)",
            "ternaryPosition(false)",
            "arrayLiteralPosition",
            "elementStorePosition",
            "elementPushPosition",
        ],
        &["1", "2", "11", "4", "10", "3", "5", "6", "7", "8", "9"],
    );
}

#[test]
fn a_float_to_integer_array_coercion_reports_a_range_error() {
    assert_crate_aborts_with(
        "rd41_array_f32_fraction",
        "rd41_arrf32frac",
        "export function f(): number { const a: f32[] = [1.5]; const b: i64[] = a; return b[0]; }",
        "f",
        "1.5",
        "RangeError",
    );
    assert_crate_aborts_with(
        "rd41_array_number_fraction",
        "rd41_arrnumfrac",
        "export function f(): number { const a: number[] = [1.5]; const b: u64[] = a; return b[0]; }",
        "f",
        "1.5",
        "RangeError",
    );
}
