use std::sync::atomic::{AtomicU64, Ordering};

use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};
use ts_aot_test_support::run_generated_crate;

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

fn normalized(rust: &str) -> String {
    rust.chars().filter(|c| !c.is_whitespace()).collect()
}

fn node_ts(label: &str, source: &str) -> String {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_rd63_{}_{}_{}",
        std::process::id(),
        label,
        counter
    ));
    std::fs::create_dir_all(&dir).expect("create the node fixture directory");
    let _directory = NodeFixtureDirectory(dir.clone());
    let file = dir.join("fixture.ts");
    std::fs::write(&file, format!("{source}\nconsole.log(String(got()));\n"))
        .expect("write the node fixture");
    let output = std::process::Command::new("node")
        .arg("--experimental-strip-types")
        .arg(&file)
        .output()
        .expect("run node");
    assert!(
        output.status.success(),
        "{label}: node must run the fixture;\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn main_source(package: &str, string_result: bool) -> String {
    let print = if string_result {
        format!("println!(\"{{}}\", {package}::got(&ctx).to_std_string_lossy());")
    } else {
        format!("println!(\"{{}}\", {package}::got(&ctx));")
    };
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\nstruct NoHost;\nimpl Host for NoHost {{}}\n\n\
         fn main() {{\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    {print}\n}}\n"
    )
}

fn aot_number(package: &str, rust: &str) -> String {
    let stdout = run_generated_crate(package, rust, &main_source(package, false));
    stdout.lines().last().unwrap_or_default().trim().to_owned()
}

fn aot_string(package: &str, rust: &str) -> String {
    let stdout = run_generated_crate(package, rust, &main_source(package, true));
    stdout.lines().last().unwrap_or_default().trim().to_owned()
}

fn catch_source(
    thrown: &str,
    annotation: &str,
    result: &str,
    body: &str,
    coercion: Option<&str>,
) -> String {
    let bind = coercion.map_or_else(
        || format!("catch (e{annotation}) {{ {body} }}"),
        |coercion| format!("catch (e) {{ e = {coercion}(e); {body} }}"),
    );
    format!("export function got(): {result} {{ try {{ throw {thrown}; }} {bind} }}")
}

const CATCH_STRING_CASES: &[(&str, &str, &str)] = &[
    ("rd63_str_negative_zero", "-0", "0"),
    ("rd63_str_large_exponent", "1e21", "1e+21"),
    ("rd63_str_small_exponent", "1e-7", "1e-7"),
    ("rd63_str_null", "null", "null"),
    ("rd63_str_undefined", "undefined", "undefined"),
    ("rd63_str_bool", "true", "true"),
    ("rd63_str_fraction", "0.5", "0.5"),
    ("rd63_str_integer", "100", "100"),
    ("rd63_str_nan", "NaN", "NaN"),
    ("rd63_str_infinity", "Infinity", "Infinity"),
];

#[test]
fn a_string_typed_catch_binding_formats_like_javascript() {
    for (label, thrown, expected) in CATCH_STRING_CASES {
        let node = catch_source(thrown, "", "string", "return e;", Some("String"));
        assert_eq!(
            node_ts(label, &node),
            *expected,
            "{label}: the node oracle must print {expected}"
        );
        let rust = rust_of(&catch_source(
            thrown,
            ": string",
            "string",
            "return e;",
            None,
        ));
        assert_eq!(
            aot_string(label, &rust),
            *expected,
            "{label}: the generated crate must print {expected}; rust:\n{rust}"
        );
    }
}

const CATCH_NUMBER_CASES: &[(&str, &str, &str, &str)] = &[
    ("rd63_num_null", "null", "return e;", "0"),
    (
        "rd63_num_undefined",
        "undefined",
        "return e !== e ? 1 : 0;",
        "1",
    ),
    ("rd63_num_hex", "\"0x10\"", "return e;", "16"),
    ("rd63_num_binary", "\"0b101\"", "return e;", "5"),
    ("rd63_num_octal", "\"0o17\"", "return e;", "15"),
    ("rd63_num_exponent", "\"1e3\"", "return e;", "1000"),
    ("rd63_num_blank", "\"   \"", "return e;", "0"),
    ("rd63_num_empty", "\"\"", "return e;", "0"),
    ("rd63_num_true", "true", "return e;", "1"),
    ("rd63_num_false", "false", "return e;", "0"),
    (
        "rd63_num_infinity_string",
        "\"Infinity\"",
        "return e > 1e308 ? 1 : 0;",
        "1",
    ),
    (
        "rd63_num_negative_infinity_string",
        "\"-Infinity\"",
        "return e < -1e308 ? 1 : 0;",
        "1",
    ),
    (
        "rd63_num_trailing_garbage",
        "\"12px\"",
        "return e !== e ? 1 : 0;",
        "1",
    ),
    (
        "rd63_num_signed_hex",
        "\"-0x10\"",
        "return e !== e ? 1 : 0;",
        "1",
    ),
    (
        "rd63_num_negative_zero_string",
        "\"-0\"",
        "return 1 / e < 0 ? 1 : 0;",
        "1",
    ),
];

#[test]
fn a_number_typed_catch_binding_converts_like_javascript() {
    for (label, thrown, body, expected) in CATCH_NUMBER_CASES {
        let node = catch_source(thrown, "", "number", body, Some("Number"));
        assert_eq!(
            node_ts(label, &node),
            *expected,
            "{label}: the node oracle must print {expected}"
        );
        let rust = rust_of(&catch_source(thrown, ": number", "number", body, None));
        assert_eq!(
            aot_number(label, &rust),
            *expected,
            "{label}: the generated crate must print {expected}; rust:\n{rust}"
        );
    }
}

type BigIntCase = (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    bool,
);

const BIGINT_CASES: &[BigIntCase] = &[
    (
        "rd63_bigint_into_string",
        "1n",
        ": string",
        "string",
        "return e;",
        "String",
        "1",
        true,
    ),
    (
        "rd63_bigint_into_number",
        "1n",
        ": number",
        "number",
        "return e;",
        "Number",
        "1",
        false,
    ),
    (
        "rd63_bigint_from_number",
        "5",
        ": bigint",
        "number",
        "return Number(e);",
        "BigInt",
        "5",
        false,
    ),
    (
        "rd63_bigint_from_bool",
        "true",
        ": bigint",
        "number",
        "return Number(e);",
        "BigInt",
        "1",
        false,
    ),
    (
        "rd63_bigint_binding",
        "7n",
        ": bigint",
        "number",
        "return Number(e);",
        "BigInt",
        "7",
        false,
    ),
    (
        "rd63_bigint_negative_into_string",
        "-12n",
        ": string",
        "string",
        "return e;",
        "String",
        "-12",
        true,
    ),
];

#[test]
fn a_thrown_bigint_survives_the_catch_binding() {
    for (label, thrown, annotation, result, body, coercion, expected, string_result) in BIGINT_CASES
    {
        let node = catch_source(thrown, "", result, body, Some(coercion));
        assert_eq!(
            node_ts(label, &node),
            *expected,
            "{label}: the node oracle must print {expected}"
        );
        let rust = rust_of(&catch_source(thrown, annotation, result, body, None));
        let actual = if *string_result {
            aot_string(label, &rust)
        } else {
            aot_number(label, &rust)
        };
        assert_eq!(
            actual, *expected,
            "{label}: the generated crate must print {expected}; rust:\n{rust}"
        );
    }
}

const INTEGER_REFUSAL_CASES: &[(&str, &str, &str, &str)] = &[
    ("rd63_int_u8_out_of_range", "300", "u8", "300"),
    ("rd63_int_u8_negative", "-1", "u8", "-1"),
    ("rd63_int_i64_huge", "1e30", "i64", "1e+30"),
    ("rd63_int_i8_fractional", "\"1.5\"", "i8", "1.5"),
];

#[test]
fn an_out_of_range_integer_catch_binding_is_refused_instead_of_saturated() {
    for (label, thrown, width, node_expected) in INTEGER_REFUSAL_CASES {
        let node = format!(
            "export function got(): number {{ try {{ throw {thrown}; }} catch (e) {{ return e; }} }}"
        );
        assert_eq!(
            node_ts(label, &node),
            *node_expected,
            "{label}: the node oracle reports the value it binds"
        );
        let source = format!(
            "export function got(): number {{ try {{ try {{ throw {thrown}; }} catch (e: {width}) \
             {{ return e; }} return 0; }} catch (err) {{ return 1; }} }}"
        );
        let rust = rust_of(&source);
        let norm = normalized(&rust);
        assert!(
            norm.contains(&format!("__ts_aot_array_integer_element::<{width}>")),
            "{label}: the fallback must narrow with the checked integer helper; rust:\n{rust}"
        );
        assert!(
            !norm.contains(&format!("asu{width}")) && !norm.contains(&format!("asi{width}")),
            "{label}: the fallback must not saturate with a Rust `as`; rust:\n{rust}"
        );
        assert_eq!(
            aot_number(label, &rust),
            "1",
            "{label}: an unrepresentable integer payload must raise the checked RangeError, which \
             the enclosing handler observes, instead of a saturated value; rust:\n{rust}"
        );
    }
}

const INTEGER_IN_RANGE_CASES: &[(&str, &str, &str, &str)] = &[
    ("rd63_int_u8_from_string", "\"16\"", "u8", "16"),
    ("rd63_int_u8_in_range", "200", "u8", "200"),
    ("rd63_int_i8_from_string", "\"-12\"", "i8", "-12"),
];

#[test]
fn an_in_range_integer_catch_binding_still_converts() {
    for (label, thrown, width, expected) in INTEGER_IN_RANGE_CASES {
        let node = catch_source(thrown, "", "number", "return e;", Some("Number"));
        assert_eq!(
            node_ts(label, &node),
            *expected,
            "{label}: the node oracle must print {expected}"
        );
        let annotation = format!(": {width}");
        let rust = rust_of(&catch_source(
            thrown,
            &annotation,
            "number",
            "return e;",
            None,
        ));
        assert_eq!(
            aot_number(label, &rust),
            *expected,
            "{label}: the generated crate must print {expected}; rust:\n{rust}"
        );
    }
}

const LOOP_CASES: &[(&str, &str, &str)] = &[
    (
        "rd63_for_in_writes_element",
        "export function got(): number { const a = [1, 2, 3]; for (const k in a) { a[0] = 7; } return a[0]; }",
        "7",
    ),
    (
        "rd63_for_in_pushes",
        "export function got(): number { const a = [1, 2]; let n = 0; for (const k in a) { a.push(9); n = n + 1; } return n; }",
        "2",
    ),
    (
        "rd63_for_of_pushes",
        "export function got(): number { const a = [1, 2]; const seen: number[] = []; for (const v of a) { seen.push(v); if (a.length < 5) { a.push(v + 10); } } return seen.length; }",
        "5",
    ),
    (
        "rd63_for_of_writes_element",
        "export function got(): number { const a = [1, 2, 3]; for (const v of a) { a[0] = v; } return a[0]; }",
        "3",
    ),
    (
        "rd63_for_in_optional_present",
        "export function got(): number { const xs: number[] | undefined = [1, 2]; let n = 0; for (const k in xs) { n = n + 1; } return n; }",
        "2",
    ),
    (
        "rd63_for_in_optional_absent",
        "export function got(): number { const xs: number[] | undefined = undefined; let n = 0; for (const k in xs) { n = n + 1; } return n; }",
        "0",
    ),
    (
        "rd63_for_in_string",
        "export function got(): number { const s = \"abc\"; let n = 0; for (const k in s) { n = n + k.length; } return n; }",
        "3",
    ),
    (
        "rd63_for_in_reassigned_key",
        "export function got(): number { const o = { a: 1 }; let r = \"\"; for (let k in o) { k = k + \"!\"; r = k; } return r.length; }",
        "2",
    ),
    (
        "rd63_for_in_index_after_write",
        "export function got(): number { const a = [1, 2, 3]; let s = 0; for (const k in a) { a[0] = k.length; s = s + a[0]; } return s; }",
        "3",
    ),
];

#[test]
fn a_loop_over_a_mutated_iterable_compiles_and_matches_node() {
    for (label, source, expected) in LOOP_CASES {
        assert_eq!(
            node_ts(label, source),
            *expected,
            "{label}: the node oracle must print {expected}"
        );
        let rust = rust_of(source);
        assert_eq!(
            aot_number(label, &rust),
            *expected,
            "{label}: the generated crate must print {expected}; rust:\n{rust}"
        );
    }
}

#[test]
fn a_for_in_over_an_unrepresentable_optional_is_refused() {
    let source = "export function got(): number { const d: Date | undefined = new Date(); let n = 0; for (const k in d) { n = n + 1; } return n; }";
    let out = compile(source);
    assert!(
        out.has_errors(),
        "an optional whose present type has no for...in lowering must be refused; got {:?}",
        out.diagnostics
    );
    assert!(
        out.diagnostics.iter().any(|diagnostic| {
            diagnostic.code.as_str() == "E0300"
                && diagnostic
                    .message
                    .contains("for...in over an optional value whose present type")
        }),
        "the refusal must be the for...in optional diagnostic, not an unrelated error; got {:?}",
        out.diagnostics
    );
    assert!(out.rust_source.is_none(), "a refused source must not emit");
}

const TYPEOF_CASES: &[(&str, &str, &str)] = &[
    (
        "rd63_typeof_string_local",
        "export function got(): string { const s = \"abc\"; return typeof s; }",
        "string",
    ),
    (
        "rd63_typeof_number_local",
        "export function got(): string { const n = 1; return typeof n; }",
        "number",
    ),
    (
        "rd63_typeof_bool_local",
        "export function got(): string { const b = true; return typeof b; }",
        "boolean",
    ),
    (
        "rd63_typeof_array_local",
        "export function got(): string { const a = [1]; return typeof a; }",
        "object",
    ),
    (
        "rd63_typeof_for_in_key",
        "export function got(): string { const a = [1]; let t = \"\"; for (const k in a) { t = typeof k; } return t; }",
        "string",
    ),
    (
        "rd63_typeof_optional_string",
        "export function got(): string { const s: string | undefined = \"abc\"; return typeof s; }",
        "string",
    ),
];

#[test]
fn typeof_a_string_typed_local_reports_the_javascript_kind() {
    for (label, source, expected) in TYPEOF_CASES {
        assert_eq!(
            node_ts(label, source),
            *expected,
            "{label}: the node oracle must print {expected}"
        );
        let rust = rust_of(source);
        assert_eq!(
            aot_string(label, &rust),
            *expected,
            "{label}: the generated crate must print {expected}; rust:\n{rust}"
        );
    }
}

#[test]
fn a_reassigned_catch_binding_compiles_and_keeps_the_assigned_value() {
    let source =
        "export function got(): number { try { throw 5; } catch (e: number) { e = 9; return e; } }";
    assert_eq!(node_ts("rd63_catch_reassign", source), "9");
    let rust = rust_of(source);
    assert_eq!(
        aot_number("rd63_catch_reassign", &rust),
        "9",
        "the catch binding must be mutable when the body assigns it; rust:\n{rust}"
    );
}

#[test]
fn a_symbol_typed_catch_binding_refuses_without_aborting() {
    let source = "export function got(): number { try { try { throw 5; } catch (e: symbol) { return 1; } return 0; } catch (err) { return 2; } }";
    let node = "export function got(): number { try { try { throw 5; } catch (e) { return 1; } return 0; } catch (err) { return 2; } }";
    assert_eq!(
        node_ts("rd63_catch_symbol", node),
        "1",
        "the node oracle binds the raw payload and runs the handler"
    );
    let rust = rust_of(source);
    assert!(
        normalized(&rust).contains("__ts_aot_catch_refuse::<i64>"),
        "a payload that cannot be bound to the catch parameter's own type must be refused through \
         the checked helper; rust:\n{rust}"
    );
    assert_eq!(
        aot_number("rd63_catch_symbol", &rust),
        "2",
        "the refusal must be a JavaScript exception the enclosing handler observes, never a \
         `resume_unwind` that aborts the process; rust:\n{rust}"
    );
}

#[test]
fn a_class_typed_catch_binding_over_a_primitive_throw_is_refused() {
    let source = "class E { code: number = 3; } export function got(): number { try { throw 5; } catch (e: E) { return 1; } }";
    assert_eq!(node_ts("rd63_catch_class", source), "1");
    let out = compile(source);
    let message = out
        .diagnostics
        .errors()
        .find(|diagnostic| diagnostic.code.as_str() == "E0300")
        .map_or_else(
            || {
                panic!(
                    "a class-typed catch binding over a primitive must be refused; got {:?}",
                    out.diagnostics
                )
            },
            |diagnostic| diagnostic.message.clone(),
        );
    assert!(
        message.contains("panic boundary"),
        "the refusal must explain the panic-payload boundary; got {message}"
    );
    assert!(
        out.rust_source.is_none(),
        "a refused source must not emit a crate"
    );
}
