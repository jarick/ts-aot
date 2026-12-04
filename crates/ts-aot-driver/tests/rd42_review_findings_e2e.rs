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
        "ts_aot_rd42_{}_{}_{}",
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

const UNICODE_IS_NAN_SOURCE: &str = r"
export function f01(): boolean { return isNaN('€'); }
export function f02(): boolean { return isNaN('中'); }
export function f03(): boolean { return isNaN('\uFEFF1'); }
export function f04(): boolean { return isNaN('\uFEFF'); }
export function f05(): boolean { return isNaN('\u00851'); }
export function f06(): boolean { return isNaN('\u00A01'); }
export function f07(): boolean { return isNaN('\u20281'); }
export function f08(): boolean { return isNaN('\u30001'); }
export function f09(): boolean { return isNaN('\u000B1'); }
export function f10(): boolean { return isNaN('\u000C1'); }
export function f11(): boolean { return isNaN('\u16801'); }
export function f12(): boolean { return isNaN('a'); }
export function f13(): boolean { return isNaN(''); }
export function f14(): boolean { return isNaN('12'); }
export function f15(): boolean { return isNaN('  12  '); }
export function f16(): boolean { return isNaN('0x10'); }
export function f17(): boolean { return isNaN('0b101'); }
export function f18(): boolean { return isNaN('0o17'); }
export function f19(): boolean { return isNaN('-0x10'); }
export function f20(): boolean { return isNaN('0x'); }
export function f21(): boolean { return isNaN('\u20001'); }
export function f22(): boolean { return isNaN('\u202F1'); }
export function f23(): boolean { return isNaN('\u205F1'); }
export function f24(): boolean { return isNaN('\u200A1'); }
export function f25(): boolean { return isNaN('\u00091'); }
export function f26(): boolean { return isNaN('\u000A1'); }
export function f27(): boolean { return isNaN('\u000D1'); }
export function f28(): boolean { return isNaN('\u20291'); }
export function f29(): boolean { return isNaN('€1'); }
export function f30(): boolean { return isNaN('€ 1'); }
";

const UNICODE_IS_NAN_CALLS: &[&str] = &[
    "f01", "f02", "f03", "f04", "f05", "f06", "f07", "f08", "f09", "f10", "f11", "f12", "f13",
    "f14", "f15", "f16", "f17", "f18", "f19", "f20", "f21", "f22", "f23", "f24", "f25", "f26",
    "f27", "f28", "f29", "f30",
];

const UNICODE_IS_NAN_EXPECTED: &[&str] = &[
    "true", "true", "false", "false", "true", "false", "false", "false", "false", "false", "false",
    "true", "false", "false", "false", "false", "false", "false", "true", "true", "false", "false",
    "false", "false", "false", "false", "false", "false", "true", "true",
];

#[test]
fn a_multi_byte_is_nan_literal_matches_node_instead_of_panicking() {
    run_shapes(
        "rd42_isnan_unicode",
        "rd42_isnan_unicode",
        UNICODE_IS_NAN_SOURCE,
        UNICODE_IS_NAN_CALLS,
        UNICODE_IS_NAN_EXPECTED,
    );
}

#[test]
fn a_multi_byte_is_nan_literal_folds_without_reaching_the_string_runtime() {
    let rust = rust_of(UNICODE_IS_NAN_SOURCE);
    let flat = normalized(&rust);
    assert!(
        !flat.contains("JsString::from"),
        "a literal isNaN argument must be folded, not lowered as a string, got:\n{rust}"
    );
    assert!(
        flat.contains("returntrue;") && flat.contains("returnfalse;"),
        "the folded predicate must be a boolean literal, got:\n{rust}"
    );
}

const TEMPLATE_IS_NAN_SOURCE: &str = r"
export function f1(): boolean { return isNaN(`1`); }
export function f2(): boolean { return isNaN(``); }
export function f3(): boolean { return isNaN(` 12 `); }
export function f4(): boolean { return isNaN(`a`); }
export function f5(): boolean { return isNaN(`0x10`); }
export function f6(): boolean { return isNaN(`\uFEFF1`); }
export function f7(): boolean { return isNaN(`\u00851`); }
export function f8(): boolean { return isNaN(`€`); }
export function f9(): boolean { return isNaN(`Infinity`); }
export function f10(): boolean { return isNaN(`NaN`); }
";

const TEMPLATE_IS_NAN_CALLS: &[&str] =
    &["f1", "f2", "f3", "f4", "f5", "f6", "f7", "f8", "f9", "f10"];

const TEMPLATE_IS_NAN_EXPECTED: &[&str] = &[
    "false", "false", "false", "true", "false", "false", "true", "true", "false", "true",
];

#[test]
fn a_no_substitution_template_is_nan_argument_folds_to_a_number() {
    run_shapes(
        "rd42_isnan_template",
        "rd42_isnan_template",
        TEMPLATE_IS_NAN_SOURCE,
        TEMPLATE_IS_NAN_CALLS,
        TEMPLATE_IS_NAN_EXPECTED,
    );
    let rust = rust_of(TEMPLATE_IS_NAN_SOURCE);
    let flat = normalized(&rust);
    assert!(
        flat.contains("returntrue;") && flat.contains("returnfalse;"),
        "a no-substitution template must fold to a boolean literal, got:\n{rust}"
    );
    assert!(
        !flat.contains(":f64="),
        "a folded template isNaN argument must not be assigned to an f64 temp, got:\n{rust}"
    );
}

#[test]
fn an_unknown_is_nan_argument_type_is_refused_instead_of_emitting_broken_rust() {
    assert_refused_with(
        "rd42_isnan_substitution_template",
        r"export function f(): boolean { const x: number = 1; return isNaN(`${x}`); }",
        "E0406",
        "isNaN argument must be a number",
    );
    assert_refused_with(
        "rd42_isnan_substitution_template_around",
        r"export function f(): boolean { const x: number = 1; return isNaN(`a${x}b`); }",
        "E0406",
        "isNaN argument must be a number",
    );
    assert_refused_with(
        "rd42_isnan_math",
        "export function f(): boolean { return isNaN(Math); }",
        "E0406",
        "isNaN argument must be a number",
    );
    assert_refused_with(
        "rd42_isnan_string_global",
        "export function f(): boolean { return isNaN(String); }",
        "E0406",
        "isNaN argument must be a number",
    );
    assert_refused_with(
        "rd42_isnan_number_global",
        "export function f(): boolean { return isNaN(Number); }",
        "E0406",
        "isNaN argument must be a number",
    );
    assert_refused_with(
        "rd42_isnan_console",
        "export function f(): boolean { return isNaN(console); }",
        "E0406",
        "isNaN argument must be a number",
    );
    assert_refused_with(
        "rd42_number_is_nan",
        r"export function f(): boolean { return Number.isNaN(`1`); }",
        "E0406",
        "Number.isNaN",
    );
    assert_refused_with(
        "rd42_math_abs_template",
        r"export function f(): number { return Math.abs(`1`); }",
        "E0406",
        "Math.abs argument 1 must be a number",
    );
    assert_refused_with(
        "rd42_math_abs_template_substitution",
        r"export function f(): number { const x: number = 1; return Math.abs(`${x}`); }",
        "E0406",
        "Math.abs argument 1 must be a number",
    );
}

const UNSIGNED_NEGATION_SINK_SOURCE: &str = r"
export function arrU8I64(): number { const x: u8 = 5; const a: i64[] = [-x]; return a[0]; }
export function arrU16I32(): number { const x: u16 = 5; const a: i32[] = [-x]; return a[0]; }
export function arrU32Num(): number { const x: u32 = 5; const a: number[] = [-x]; return a[0]; }
export function arrU64F64(): number { const x: u64 = 5; const a: f64[] = [-x]; return a[0]; }
export function arrU64I64(): number { const x: u64 = 5; const a: i64[] = [-x]; return a[0]; }
export function arrU64I32(): number { const x: u64 = 5; const a: i32[] = [-x]; return a[0]; }
export function pushU8I64(): number { const x: u8 = 5; const a: i64[] = []; a.push(-x); return a[0]; }
export function pushU16I32(): number { const x: u16 = 5; const a: i32[] = []; a.push(-x); return a[0]; }
export function pushU32Num(): number { const x: u32 = 5; const a: number[] = []; a.push(-x); return a[0]; }
export function pushU64F64(): number { const x: u64 = 5; const a: f64[] = []; a.push(-x); return a[0]; }
export function pushU64I64(): number { const x: u64 = 5; const a: i64[] = []; a.push(-x); return a[0]; }
export function setU64I64(): number { const x: u64 = 5; const a: i64[] = [0]; a[0] = -x; return a[0]; }
export function setU8I64(): number { const x: u8 = 5; const a: i64[] = [0]; a[0] = -x; return a[0]; }
export function mulU64(): number { const x: u64 = 3; const y: u64 = 4; const a: i64[] = [-(x * y)]; return a[0]; }
export function mulU8(): number { const x: u8 = 3; const y: u8 = 4; const a: i64[] = [-(x * y)]; return a[0]; }
export function signedI64(): number { const x: i64 = 5; const a: i64[] = [-x]; return a[0]; }
export function signedI32(): number { const x: i32 = 5; const a: i32[] = [-x]; return a[0]; }
function takeI64(v: i64): number { return v; }
export function argU64(): number { const x: u64 = 5; return takeI64(-x); }
export function argU8(): number { const x: u8 = 5; return takeI64(-x); }
function retU64(): i64 { const x: u64 = 5; return -x; }
export function retCall(): number { return retU64(); }
function retArrU64(): i64[] { const x: u64 = 5; return [-x]; }
export function retArrCall(): number { return retArrU64()[0]; }
export function nested(): number { const x: u64 = 5; const a: i64[] = [-(-x)]; return a[0]; }
";

const UNSIGNED_NEGATION_SINK_CALLS: &[&str] = &[
    "arrU8I64",
    "arrU16I32",
    "arrU32Num",
    "arrU64F64",
    "arrU64I64",
    "arrU64I32",
    "pushU8I64",
    "pushU16I32",
    "pushU32Num",
    "pushU64F64",
    "pushU64I64",
    "setU64I64",
    "setU8I64",
    "mulU64",
    "mulU8",
    "signedI64",
    "signedI32",
    "argU64",
    "argU8",
    "retCall",
    "retArrCall",
    "nested",
];

const UNSIGNED_NEGATION_SINK_EXPECTED: &[&str] = &[
    "-5", "-5", "-5", "-5", "-5", "-5", "-5", "-5", "-5", "-5", "-5", "-5", "-5", "-12", "-12",
    "-5", "-5", "-5", "-5", "-5", "-5", "5",
];

#[test]
fn an_unsigned_negation_in_an_array_sink_matches_node() {
    run_shapes(
        "rd42_unsigned_sink",
        "rd42_unsigned_sink",
        UNSIGNED_NEGATION_SINK_SOURCE,
        UNSIGNED_NEGATION_SINK_CALLS,
        UNSIGNED_NEGATION_SINK_EXPECTED,
    );
}

#[test]
fn an_unsigned_negation_in_an_array_sink_uses_the_checked_wide_negation() {
    let rust = rust_of(UNSIGNED_NEGATION_SINK_SOURCE);
    let flat = normalized(&rust);
    assert!(
        flat.contains("__ts_aot_array_integer_element_from::<i64,i128>(-((x)asi128))"),
        "an array sink must negate the unsigned operand in the wide integer domain, got:\n{rust}"
    );
    assert!(
        flat.contains("__ts_aot_array_integer_element_from::<i32,i128>(-((x)asi128))"),
        "a narrower array sink must negate the unsigned operand in the wide integer domain, \
         got:\n{rust}"
    );
    assert!(
        !flat.contains("__ts_aot_array_integer_element_from::<i64,u64>"),
        "an array sink must not wrap the raw unsigned negation token, got:\n{rust}"
    );
    assert!(
        !flat.contains("_from::<i64,u64>(-(x))"),
        "an array sink must not emit a raw `-(x)` for an unsigned operand, got:\n{rust}"
    );
}

const UNSIGNED_NEGATION_INFER_SOURCE: &str = r"
export function inferU8(): number { const x: u8 = 5; const z = -x; return z; }
export function inferU16(): number { const x: u16 = 5; const z = -x; return z; }
export function inferU32(): number { const x: u32 = 5; const z = -x; return z; }
export function inferU64(): number { const x: u64 = 5; const z = -x; return z; }
export function inferU8Big(): number { const x: u8 = 200; const z = -x; return z; }
export function inferU16Big(): number { const x: u16 = 40000; const z = -x; return z; }
export function inferU32Big(): number { const x: u32 = 4000000000; const z = -x; return z; }
export function inferU64Big(): number { const x: u64 = 18446744073709551615; const z = -x; return z; }
function takesI16(v: i16): number { return v; }
function takesI64(v: i64): number { return v; }
function takesNum(v: number): number { return v; }
export function argI16(): number { const x: u8 = 5; return takesI16(-x); }
export function argI64(): number { const x: u32 = 5; return takesI64(-x); }
export function argNum(): number { const x: u64 = 5; return takesNum(-x); }
export function arithExpr(): number { const x: u8 = 5; return -x + 1; }
export function arithExprU64(): number { const x: u64 = 5; return -x * 2; }
export function arrayElem(): number { const x: u8 = 5; const a: number[] = [-x]; return a[0]; }
export function doubleNegU8(): number { const x: u8 = 5; return -(-x); }
export function doubleNegU64(): number { const x: u64 = 5; return -(-x); }
export function doubleNegU32Big(): number { const x: u32 = 4000000000; return -(-x); }
export function viaParam(x: u8): number { return -x; }
export function viaGlobal(): number { return -g; }
const g: u16 = 7;
";

const UNSIGNED_NEGATION_INFER_CALLS: &[&str] = &[
    "inferU8",
    "inferU16",
    "inferU32",
    "inferU64",
    "inferU8Big",
    "inferU16Big",
    "inferU32Big",
    "inferU64Big",
    "argI16",
    "argI64",
    "argNum",
    "arithExpr",
    "arithExprU64",
    "arrayElem",
    "doubleNegU8",
    "doubleNegU64",
    "doubleNegU32Big",
    "viaParam(5)",
    "viaGlobal",
];

const UNSIGNED_NEGATION_INFER_EXPECTED: &[&str] = &[
    "-5",
    "-5",
    "-5",
    "-5",
    "-200",
    "-40000",
    "-4000000000",
    "-18446744073709552000",
    "-5",
    "-5",
    "-5",
    "-4",
    "-10",
    "-5",
    "5",
    "5",
    "4000000000",
    "-5",
    "-7",
];

#[test]
fn an_inferred_unsigned_negation_keeps_the_java_script_value() {
    run_shapes(
        "rd42_unsigned_infer",
        "rd42_unsigned_infer",
        UNSIGNED_NEGATION_INFER_SOURCE,
        UNSIGNED_NEGATION_INFER_CALLS,
        UNSIGNED_NEGATION_INFER_EXPECTED,
    );
}

#[test]
fn an_inferred_unsigned_negation_gets_a_signed_or_float_local() {
    let rust = rust_of(UNSIGNED_NEGATION_INFER_SOURCE);
    let flat = normalized(&rust);
    for expected in ["letz:i16=", "letz:i32=", "letz:i64=", "letz:f64="] {
        assert!(
            flat.contains(expected),
            "an inferred unsigned negation must not keep the unsigned type; expected \
             {expected:?} in:\n{rust}"
        );
    }
    assert!(
        !flat.contains("letz:u8=") && !flat.contains("letz:u16=") && !flat.contains("letz:u32="),
        "an inferred unsigned negation must not keep a narrow unsigned type, got:\n{rust}"
    );
}

#[test]
fn an_explicitly_unsigned_negation_destination_still_throws() {
    assert_crate_aborts_with(
        "rd42_unsigned_explicit_u64",
        "rd42_unsigned_explicit_u64",
        "export function f(): number { const x: u64 = 5; const z: u64 = -x; return z; }",
        "f",
        "-5",
        "RangeError",
    );
    assert_crate_aborts_with(
        "rd42_unsigned_explicit_u8",
        "rd42_unsigned_explicit_u8",
        "export function f(): number { const x: u8 = 5; const z: u8 = -x; return z; }",
        "f",
        "-5",
        "RangeError",
    );
}

const BIG_SWITCH_CASE_SOURCE: &str = r"
export function f1(): number { const x: u64 = 12345678901234567168; switch (x) { case 12345678901234568000: return 11; default: return 22; } }
export function f2(): number { const x: u64 = 12345678901234568000; switch (x) { case 12345678901234567168: return 11; default: return 22; } }
export function f3(): number { const x: i64 = 9007199254740993; switch (x) { case 9007199254740992: return 11; default: return 22; } }
export function f4(): number { const x: i64 = 9007199254740992; switch (x) { case 9007199254740993: return 11; default: return 22; } }
export function f5(): number { const y: f64 = 12345678901234568000; const x: u64 = y; switch (x) { case 12345678901234567168: return 11; default: return 22; } }
export function f6(): number { const y: f64 = 12345678901234567168; const x: u64 = y; switch (x) { case 12345678901234568000: return 11; default: return 22; } }
export function g1(): number { const x: number = 9007199254740992; switch (x) { case 9007199254740992: return 11; default: return 22; } }
export function g2(): number { const x: number = 9007199254740992; switch (x) { case 9007199254740993: return 11; default: return 22; } }
export function g3(): number { const x: u64 = 18446744073709551615; switch (x) { case 18446744073709551615: return 11; default: return 22; } }
export function g4(): number { const x: i64 = -9223372036854775808; switch (x) { case -9223372036854775808: return 11; default: return 22; } }
export function g5(): number { const x: u64 = 9007199254740993; switch (x) { case 9007199254740992: return 11; default: return 22; } }
export function g6(): number { const x: u64 = 9007199254740992; switch (x) { case 9007199254740993: return 11; default: return 22; } }
export function g7(): number { const x: u64 = 9007199254740994; switch (x) { case 9007199254740992: return 11; default: return 22; } }
export function g8(): number { const x: f64 = 2.5; switch (x) { case 2: return 11; default: return 22; } }
export function g9(): number { const x: f64 = 2.0; switch (x) { case 2: return 11; default: return 22; } }
export function g10(): number { const x: i64 = 5; switch (x) { case 5: return 11; default: return 22; } }
export function g11(): number { const x: i64 = 5; switch (x) { case 6: return 11; case 5: return 12; default: return 22; } }
export function g12(): number { const x: u64 = 12345678901234568000; switch (x) { case 5: return 11; case 12345678901234567168: return 12; default: return 22; } }
export function g13(): number { const x: i64 = 9007199254740992; switch (x) { case 9007199254740992: return 11; case 9007199254740993: return 12; default: return 22; } }
export function g14(): number { const x: i64 = 9007199254740993; switch (x) { case 9007199254740992: return 11; case 9007199254740993: return 12; default: return 22; } }
export function g15(): number { const x: u64 = 18446744073709551614; switch (x) { case 18446744073709551615: return 11; default: return 22; } }
export function g16(): number { const x: f64 = 9007199254740993; switch (x) { case 9007199254740992: return 11; default: return 22; } }
export function g17(): number { const x: number = 1; switch (x) { case 1.5: return 11; case 1: return 12; default: return 22; } }
export function g18(): number { const y: f64 = 9007199254740993; const x: u64 = y; switch (x) { case 9007199254740992: return 11; default: return 22; } }
export function g19(): number { const x: u8 = 3; switch (x) { case 1: return 11; case 3: return 12; default: return 22; } }
export function h1(): number { const x: u64 = 12345678901234567168; switch (x) { case 1.2345678901234568e19: return 11; default: return 22; } }
";

const BIG_SWITCH_CASE_CALLS: &[&str] = &[
    "f1", "f2", "f3", "f4", "f5", "f6", "g1", "g2", "g3", "g4", "g5", "g6", "g7", "g8", "g9",
    "g10", "g11", "g12", "g13", "g14", "g15", "g16", "g17", "g18", "g19", "h1",
];

const BIG_SWITCH_CASE_EXPECTED: &[&str] = &[
    "11", "11", "11", "11", "11", "11", "11", "11", "11", "11", "11", "11", "22", "22", "11", "11",
    "12", "12", "11", "11", "11", "11", "12", "11", "12", "11",
];

#[test]
fn a_switch_case_above_two_to_the_fifty_third_matches_node() {
    run_shapes(
        "rd42_big_switch_case",
        "rd42_big_switch_case",
        BIG_SWITCH_CASE_SOURCE,
        BIG_SWITCH_CASE_CALLS,
        BIG_SWITCH_CASE_EXPECTED,
    );
}

#[test]
fn a_large_switch_case_compares_in_the_number_domain() {
    let rust = rust_of(BIG_SWITCH_CASE_SOURCE);
    let flat = normalized(&rust);
    assert!(
        flat.contains("_if(__switch_disc_1asf64)=="),
        "a large integer case must compare in the java-script number domain, got:\n{rust}"
    );
    assert!(
        flat.contains("match__switch_disc_1{"),
        "a large integer case must keep the `match` lowering, got:\n{rust}"
    );
    assert!(
        flat.contains("matchx{5=>"),
        "an ordinary small integer case must keep the exact integer arm, got:\n{rust}"
    );
}
