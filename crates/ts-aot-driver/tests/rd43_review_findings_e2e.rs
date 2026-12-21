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

fn node_lines(label: &str, source: &str, calls: &[String]) -> Vec<String> {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_rd43_{}_{}_{}",
        std::process::id(),
        label,
        counter
    ));
    std::fs::create_dir_all(&dir).expect("create the node fixture directory");
    let _directory = NodeFixtureDirectory(dir.clone());
    let file = dir.join("fixture.ts");
    let mut script = String::from(source);
    for call in calls {
        let _ = writeln!(script, "console.log(String({call}()));");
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
    format!("{package}::{call}(&ctx)")
}

fn main_printing(calls: &[String]) -> String {
    let mut body = String::new();
    for call in calls {
        let _ = writeln!(body, "    println!(\"{{}}\", {call});");
    }
    preamble(&body)
}

fn aot_lines(package: &str, rust: &str, calls: &[String]) -> Vec<String> {
    let with_ctx: Vec<String> = calls.iter().map(|call| aot_call(package, call)).collect();
    let stdout = run_generated_crate(package, rust, &main_printing(&with_ctx));
    stdout.lines().map(|line| line.trim().to_owned()).collect()
}

fn run_matching_node(label: &str, package: &str, source: &str, calls: &[String]) {
    let expected = node_lines(label, source, calls);
    let rust = rust_of(source);
    assert_eq!(
        aot_lines(package, &rust, calls),
        expected,
        "{label}: the generated crate must print the node values"
    );
}

fn assert_refused_with(label: &str, source: &str, code: &str, needle: &str) -> DriverOutput {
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
    out
}

fn assert_crate_aborts_with(
    label: &str,
    package: &str,
    source: &str,
    call: &str,
    node_printed: &str,
    needle: &str,
) {
    let printed = node_lines(label, source, &[call.to_owned()]);
    assert_eq!(
        printed,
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

const BITWISE_TYPES: [(&str, &str); 4] = [
    ("u8", "255"),
    ("u16", "65535"),
    ("u32", "4294967295"),
    ("u64", "18446744073709551615"),
];

const BITWISE_OPS: [(&str, &str); 6] = [
    ("or", "| 0"),
    ("and", "& 255"),
    ("xor", "^ 5"),
    ("shl", "<< 1"),
    ("shr", ">> 1"),
    ("not", "~"),
];

fn bitwise_expr(op_label: &str, op: &str) -> String {
    if op_label == "not" {
        "~(-x)".to_owned()
    } else {
        format!("(-x) {op}")
    }
}

fn push_bitwise_values(source: &mut String, calls: &mut Vec<String>, ty: &str, max: &str) {
    for (label, value) in [("z", "0"), ("o", "1"), ("f", "5"), ("m", max)] {
        for (op_label, op) in BITWISE_OPS {
            let expr = bitwise_expr(op_label, op);
            let name = format!("v_{ty}_{label}_{op_label}");
            let _ = writeln!(
                source,
                "export function {name}(): number {{ const x: {ty} = {value}; return {expr}; }}"
            );
            calls.push(name);
        }
    }
}

fn push_bitwise_positions(source: &mut String, calls: &mut Vec<String>, ty: &str) {
    for (op_label, op) in BITWISE_OPS {
        let expr = bitwise_expr(op_label, op);
        for (prefix, body) in [
            (
                "local",
                format!("const x: {ty} = 5; const z = {expr}; return z;"),
            ),
            (
                "array",
                format!("const x: {ty} = 5; const a: number[] = [{expr}]; return a[0];"),
            ),
            ("arg", format!("const x: {ty} = 5; return id({expr});")),
        ] {
            let name = format!("{prefix}_{ty}_{op_label}");
            let _ = writeln!(source, "export function {name}(): number {{ {body} }}");
            calls.push(name);
        }
        let name = format!("ternary_{ty}_{op_label}");
        let _ = writeln!(
            source,
            "export function {name}(): number {{ const x: {ty} = 5; return (x > 0 ? ({expr}) : 7); }}"
        );
        calls.push(name);
        if op_label != "not" {
            let compound = match op_label {
                "or" => "|= (-x)",
                "and" => "&= (-x)",
                "xor" => "^= (-x)",
                "shl" => "<<= (-x)",
                _ => ">>= (-x)",
            };
            let name = format!("compound_{ty}_{op_label}");
            let _ = writeln!(
                source,
                "export function {name}(): number {{ const x: {ty} = 5; let z: number = 0; z {compound}; return z; }}"
            );
            calls.push(name);
        }
    }
}

fn push_signed_bitwise_values(source: &mut String, calls: &mut Vec<String>) {
    for (ty, value) in [("i8", "5"), ("i8", "-5"), ("i16", "5"), ("i16", "-5")] {
        for (op_label, op) in BITWISE_OPS {
            let expr = bitwise_expr(op_label, op);
            let label = if value.starts_with('-') { "neg" } else { "pos" };
            let name = format!("signed_{ty}_{label}_{op_label}");
            let _ = writeln!(
                source,
                "export function {name}(): number {{ const x: {ty} = {value}; return {expr}; }}"
            );
            calls.push(name);
        }
    }
}

fn unsigned_bitwise_source() -> (String, Vec<String>) {
    let mut source = String::from("function id(n: number): number { return n; }\n");
    let mut calls: Vec<String> = Vec::new();
    for (ty, max) in BITWISE_TYPES {
        push_bitwise_values(&mut source, &mut calls, ty, max);
        push_bitwise_positions(&mut source, &mut calls, ty);
    }
    push_signed_bitwise_values(&mut source, &mut calls);
    (source, calls)
}

#[test]
fn an_inline_negated_unsigned_bitwise_operand_matches_node() {
    let (source, calls) = unsigned_bitwise_source();
    run_matching_node(
        "rd43_unsigned_bitwise",
        "rd43_unsigned_bitwise",
        &source,
        &calls,
    );
}

#[test]
fn an_inline_negated_unsigned_bitwise_operand_is_not_renarrowed_to_the_operand_type() {
    let (source, _) = unsigned_bitwise_source();
    let rust = rust_of(&source);
    let flat = normalized(&rust);
    for broken in [
        ")asu8)asf64",
        ")asu16)asf64",
        ")asu32)asf64",
        ")asu64)asf64",
    ] {
        assert!(
            !flat.contains(broken),
            "ToInt32 over an inline negated unsigned operand must not re-narrow to the operand \
             type; found {broken:?} in:\n{rust}"
        );
    }
    for wide in [
        "__ts_aot_array_integer_element_from::<i16,i128>(-((x)asi128))",
        "__ts_aot_array_integer_element_from::<i32,i128>(-((x)asi128))",
        "__ts_aot_array_integer_element_from::<i64,i128>(-((x)asi128))",
    ] {
        assert!(
            flat.contains(wide),
            "the signed/wide negation must reach the bitwise operand; missing {wide:?} in:\n{rust}"
        );
    }
}

const TEMPLATE_IS_NAN_INFERRED_SOURCE: &str = r"
export function f(): boolean { const x: number = 1; const s = `a${x}b`; return isNaN(s); }
export function g(): boolean { const x: number = 1; const s = `${x}`; const t = s; return isNaN(t); }
";

#[test]
fn an_inferred_template_local_is_refused_as_an_is_nan_argument() {
    assert_refused_with(
        "rd43_isnan_inferred_template",
        r"export function f(): boolean { const x: number = 1; const s = `a${x}b`; return isNaN(s); }",
        "E0406",
        "isNaN argument must be a number",
    );
    assert_refused_with(
        "rd43_isnan_inferred_template_alias",
        r"export function f(): boolean { const x: number = 1; const s = `${x}`; const t = s; return isNaN(t); }",
        "E0406",
        "isNaN argument must be a number",
    );
    let out = compile(TEMPLATE_IS_NAN_INFERRED_SOURCE);
    assert!(
        out.has_errors(),
        "the inferred template locals must be refused"
    );
    assert!(
        out.rust_source.is_none(),
        "a refused source must not emit rust"
    );
}

#[test]
fn a_tagged_template_is_refused_as_an_is_nan_argument() {
    assert_refused_with(
        "rd43_isnan_tagged_template",
        r"function tag(s: string[]): string { return s[0]; } export function f(): boolean { return isNaN(tag`1`); }",
        "E0406",
        "isNaN argument must be a number",
    );
    assert_refused_with(
        "rd43_isnan_tagged_string_first_param",
        "function tag(s: string): string { return s; } export function f(): boolean { return isNaN(tag`1`); }",
        "E0406",
        "tagged template",
    );
}

const NUMERIC_TAGGED_IS_NAN_SOURCE: &str = r"
function tagNum(s: string[]): number { return s.length; }
function tagNan(s: string[]): number { return NaN; }
export function numeric(): boolean { return isNaN(tagNum`abc`); }
export function nan(): boolean { return isNaN(tagNan`abc`); }
";

#[test]
fn a_numeric_tagged_template_keeps_the_is_nan_check() {
    run_matching_node(
        "rd43_isnan_tagged_numeric",
        "rd43_isnan_tagged_numeric",
        NUMERIC_TAGGED_IS_NAN_SOURCE,
        &["numeric".to_owned(), "nan".to_owned()],
    );
}

const INTEGER_ELEMENT_VARIABLE_SOURCE: &str = r"
export function fromU16(): number { const x: u16 = 300; const z = -x; const a: i16[] = [z]; return a[0]; }
export function fromU8(): number { const x: u8 = 100; const z = -x; const a: i8[] = [z]; return a[0]; }
export function fromU16Wide(): number { const x: u16 = 300; const z = -x; const a: i32[] = [z]; return a[0]; }
export function fromU16Number(): number { const x: u16 = 300; const z = -x; const a: number[] = [z]; return a[0]; }
export function shifted(): number { const x: u16 = 300; const z = -x; const a: i16[] = [z + 0]; return a[0]; }
";

#[test]
fn a_variable_negated_unsigned_integer_element_matches_node() {
    let calls: Vec<String> = [
        "fromU16",
        "fromU8",
        "fromU16Wide",
        "fromU16Number",
        "shifted",
    ]
    .iter()
    .map(|name| (*name).to_owned())
    .collect();
    run_matching_node(
        "rd43_integer_element_variable",
        "rd43_integer_element_variable",
        INTEGER_ELEMENT_VARIABLE_SOURCE,
        &calls,
    );
}

#[test]
fn a_variable_negated_unsigned_integer_element_uses_the_checked_conversion() {
    let rust = rust_of(INTEGER_ELEMENT_VARIABLE_SOURCE);
    let flat = normalized(&rust);
    assert!(
        flat.contains("__ts_aot_array_integer_element_from::<i16,i32>(z)"),
        "a variable-sourced i16 element must go through the checked conversion, got:\n{rust}"
    );
    assert!(
        flat.contains("__ts_aot_array_integer_element_from::<i8,i16>(z)"),
        "a variable-sourced i8 element must go through the checked conversion, got:\n{rust}"
    );
}

#[test]
fn a_variable_integer_element_that_does_not_fit_still_aborts_at_runtime() {
    assert_crate_aborts_with(
        "rd43_integer_element_range",
        "rd43_integer_element_range",
        "export function f(): number { const x: u16 = 40000; const z = -x; const a: i16[] = [z]; return a[0]; }",
        "f",
        "-40000",
        "RangeError",
    );
}

#[test]
fn literal_and_store_integer_element_mismatches_stay_refused() {
    assert_refused_with(
        "rd43_integer_element_literal",
        "export function f(): number { const a: u8[] = [-3]; return a[0]; }",
        "E0430",
        "integer",
    );
    assert_refused_with(
        "rd43_integer_element_store",
        "export function f(): number { let v = 5; const b: i32[] = [0]; b[0] = v; return b[0]; }",
        "E0430",
        "integer",
    );
}

const NUMERIC_TEMPLATE_ARGUMENT_SOURCE: &str = r"
function g(n: number): number { return n; }
export function f(): number { return g(`1`); }
";

#[test]
fn a_template_literal_as_a_numeric_argument_is_refused() {
    assert_refused_with(
        "rd43_template_numeric_arg",
        NUMERIC_TEMPLATE_ARGUMENT_SOURCE,
        "E0408",
        "string and numeric values cannot be assigned to each other",
    );
    assert_refused_with(
        "rd43_template_numeric_arg_substitution",
        "function g(n: number): number { return n; } export function f(): number { const x: number = 1; return g(`a${x}`); }",
        "E0408",
        "string and numeric values cannot be assigned to each other",
    );
}

const TEMPLATE_SWITCH_SOURCE: &str = r"
export function one(): number { switch (`1`) { case `1`: return 1; default: return 2; } }
export function trailing(): number { switch (`abc`) { case `ab`: return 11; case `abc`: return 12; default: return 13; } }
export function integerDiscriminant(): number { const x: i64 = 1; switch (x) { case `1`: return 21; default: return 22; } }
";

#[test]
fn a_template_switch_case_matches_node() {
    let calls: Vec<String> = ["one", "trailing", "integerDiscriminant"]
        .iter()
        .map(|name| (*name).to_owned())
        .collect();
    run_matching_node(
        "rd43_template_switch",
        "rd43_template_switch",
        TEMPLATE_SWITCH_SOURCE,
        &calls,
    );
}

#[test]
fn a_template_switch_case_reaches_the_generated_comparison() {
    let rust = rust_of(TEMPLATE_SWITCH_SOURCE);
    let flat = normalized(&rust);
    assert!(
        flat.contains("__switch_disc_1==ts_aot_runtime::JsString::from(\"1\")"),
        "a no-substitution template case must compare as a string, got:\n{rust}"
    );
    assert!(
        flat.contains("return1.0"),
        "the template case body must reach the generated switch, got:\n{rust}"
    );
}

#[test]
fn a_template_switch_case_with_substitutions_is_refused() {
    assert_refused_with(
        "rd43_template_switch_substitution",
        "export function f(): number { const x: number = 1; switch (`1`) { case `a${x}`: return 1; default: return 2; } }",
        "E0406",
        "switch case template literal with substitutions",
    );
}

const TAGGED_TEMPLATE_CALL_SOURCE: &str = r"
function tag2(strings: string[], sub: i64): i64 { return (strings.length as i64) * 100 + sub; }
function tagLen(strings: string[]): i64 { return strings.length as i64; }
function tag0(): number { return 7; }
export function twoArgs(): i64 { return tag2`hi ${40}!`; }
export function extraSubstitution(): i64 { return tagLen`hi ${40}!`; }
export function noArgs(): number { return tag0`x`; }
";

#[test]
fn a_tagged_template_call_passes_the_context_argument_and_matches_node() {
    let calls: Vec<String> = ["twoArgs", "extraSubstitution", "noArgs"]
        .iter()
        .map(|name| (*name).to_owned())
        .collect();
    run_matching_node(
        "rd43_tagged_template_call",
        "rd43_tagged_template_call",
        TAGGED_TEMPLATE_CALL_SOURCE,
        &calls,
    );
}

#[test]
fn a_tagged_template_call_emits_the_context_argument() {
    let rust = rust_of(TAGGED_TEMPLATE_CALL_SOURCE);
    let flat = normalized(&rust);
    assert!(
        flat.contains(
            "tag2(__ctx,ts_aot_runtime::__ts_aot_array_create(__ctx,ts_aot_runtime::bumpalo::vec!"
        ),
        "a tagged template must pass `__ctx` to the tag, got:\n{rust}"
    );
    assert!(
        flat.contains("tag0(__ctx,)"),
        "a zero-parameter tag must be called with `__ctx` and no extra arguments, got:\n{rust}"
    );
    assert!(
        !flat.contains("letmut__tmp0:()="),
        "a tagged template result must not be typed as the erased unit, got:\n{rust}"
    );
}

#[test]
fn a_tagged_template_whose_first_parameter_is_not_a_string_array_is_refused() {
    assert_refused_with(
        "rd43_tagged_string_param",
        "function tag(s: string): string { return s; } export function f(): string { return tag`1`; }",
        "E0406",
        "tag's first parameter is not a string array",
    );
    assert_refused_with(
        "rd43_tagged_numeric_first_param",
        "function tag(n: i64): i64 { return n; } export function f(): i64 { return tag`1`; }",
        "E0406",
        "tag's first parameter is not a string array",
    );
}
