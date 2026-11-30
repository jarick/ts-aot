use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};
use ts_aot_test_support::run_generated_crate_output;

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

fn node_output(label: &str, source: &str, expression: &str) -> std::process::Output {
    let dir = std::env::temp_dir().join(format!("ts_aot_fx_esc11_{}_{label}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create the node fixture directory");
    let file = dir.join("fixture.ts");
    std::fs::write(&file, format!("{source}\nconsole.log({expression});\n"))
        .expect("write the node fixture");
    let output = std::process::Command::new("node")
        .arg("--experimental-strip-types")
        .arg(&file)
        .output()
        .expect("run node --experimental-strip-types");
    let _ = std::fs::remove_dir_all(&dir);
    output
}

fn node_number(label: &str, source: &str, expression: &str) -> f64 {
    let output = node_output(label, source, expression);
    assert!(
        output.status.success(),
        "{label}: node --experimental-strip-types must run the fixture;\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout)
        .trim()
        .parse::<f64>()
        .unwrap_or_else(|_| panic!("{label}: node must print a number for `{expression}`"))
}

fn e0416<'a>(out: &'a DriverOutput, label: &str) -> &'a ts_aot_core::Diagnostic {
    let Some(diagnostic) = out
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code.as_str() == "E0416")
    else {
        panic!(
            "{label}: expected an E0416 diagnostic; got {:?}",
            out.diagnostics
        );
    };
    diagnostic
}

fn assert_refusal(label: &str, source: &str, message: &str) {
    let out = compile(source);
    let diagnostic = e0416(&out, label);
    assert!(
        diagnostic.message.contains(message),
        "{label}: the E0416 must say {message:?}; got: {}",
        diagnostic.message
    );
    assert!(
        out.rust_source.is_none(),
        "{label}: a refused source must not emit rust; got:\n{}",
        out.rust_source.unwrap_or_default()
    );
}

fn assert_node_value_and_refusal(label: &str, source: &str, expected: f64, message: &str) {
    let printed = node_number(label, source, "got()");
    assert_eq!(
        printed, expected,
        "{label}: node --experimental-strip-types must print {expected}"
    );
    assert_refusal(label, source, message);
}

fn generated_main(package: &str) -> String {
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\n\
         struct NoHost;\nimpl Host for NoHost {{}}\n\n\
         fn main() {{\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    \
         let value = {package}::got(&ctx);\n    println!(\"value={{value}}\");\n}}\n"
    )
}

fn assert_initializer_matches_node(label: &str, package: &str, source: &str, expected: f64) {
    let printed = node_number(label, source, "got()");
    assert_eq!(
        printed, expected,
        "{label}: node --experimental-strip-types must print {expected}"
    );
    let out = compile(source);
    assert!(
        !out.has_errors(),
        "{label}: node returns {expected} here, but the AOT compiler refuses the initializer: {:?}",
        out.diagnostics
    );
    let rust = out.rust_source.expect("rust_source");
    let output = run_generated_crate_output(package, &rust, &generated_main(package));
    assert!(
        output.status.success(),
        "{label}: the generated crate must build and run;\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let value: f64 = stdout
        .lines()
        .find_map(|line| line.strip_prefix("value="))
        .and_then(|value| value.trim().parse().ok())
        .unwrap_or_else(|| {
            panic!("{label}: the generated crate must print a value; got:\n{stdout}")
        });
    assert_eq!(
        value, expected,
        "{label}: the generated crate must print node's value"
    );
}

const THROWS: &str = "const f = (): number => { throw 1; };";
const THROWING_INITIALIZER: &str = "contains a closure that throws";
const UNTYPED_ITERABLE: &str = "iterates over a value the AOT frontend cannot type";
const VOID_VALUE_USE: &str =
    "the value of that closure is used even though its return type is `void`";
const NULLISH_STORE: &str = "cannot hold `undefined`";
const NULLISH_RETURN: &str = "possibly-`undefined` value where the enclosing closure";

fn throwing_class(body: &str) -> String {
    format!(
        "class A {{ x: number = (() => {{ {THROWS} {body} }})(); }}\n\
         export function got(): number {{ try {{ return new A().x; }} catch {{ return 42; }} }}\n"
    )
}

const NESTED_OPTIONAL_FORMS: &[(&str, &str)] = &[
    (
        "nested_optional_null_then_undefined",
        "const g: ((() => number) | null) | undefined = f; const h = g as () => number; return h();",
    ),
    (
        "nested_optional_undefined_then_null",
        "const g: ((() => number) | undefined) | null = f; const h = g as () => number; return h();",
    ),
    (
        "flat_optional_null_and_undefined",
        "const g: (() => number) | null | undefined = f; const h = g as () => number; return h();",
    ),
    (
        "flat_optional_undefined_and_null",
        "const g: (() => number) | undefined | null = f; const h = g as () => number; return h();",
    ),
    (
        "triple_nested_optional",
        "const g: (((() => number) | null) | undefined) | null = f; const h = g as () => number; return h();",
    ),
];

const NULLABLE_ALIAS_RETURNED_AS_A_VALUE: &[(&str, &str)] = &[
    (
        "nullable_null",
        "const g: (() => number) | null = f; return g!;",
    ),
    (
        "nullable_undefined",
        "const g: (() => number) | undefined = f; return g!;",
    ),
    (
        "nullable_both",
        "const g: (() => number) | null | undefined = f; return g!;",
    ),
    (
        "nullable_null_plain",
        "const g: (() => number) | null = f; return g;",
    ),
    (
        "nested_nullable_both",
        "const g: ((() => number) | null) | undefined = f; return g!;",
    ),
];

const PRELUDE: &str = "function g(): number { return 5; }\n";

fn ternary_wrapper(return_type: &str, condition: &str, branches: &str, tail: &str) -> String {
    format!(
        "{PRELUDE}class A {{ x: number = ((): number => {{ const c = {condition}; const f = c ? \
         ((): {return_type} => {{ {branches} }}) : ((): {return_type} => {{ {branches} }}); {tail} }})(); }}\n\
         export function got(): number {{ try {{ return new A().x; }} catch {{ return 42; }} }}\n"
    )
}

fn void_wrapper(condition: &str, tail: &str) -> String {
    ternary_wrapper("void", condition, "try { g(); } catch { }", tail)
}

fn optional_wrapper(return_type: &str, condition: &str, tail: &str) -> String {
    ternary_wrapper(return_type, condition, "return 5;", tail)
}

const VOID_VALUE_POSITION_FORMS: &[(&str, &str, f64)] = &[
    ("logical_and", "f() && 1; return 5;", 5.0),
    ("logical_or", "f() || 1; return 5;", 5.0),
    ("logical_and_rhs", "1 && f(); return 5;", 5.0),
    ("logical_or_rhs", "1 || f(); return 5;", 5.0),
    ("ternary_condition", "f() ? 1 : 2; return 5;", 5.0),
    ("template", "`${f()}`; return 5;", 5.0),
    ("addition", "f() + 1; return 5;", 5.0),
    ("subtraction", "f() - 1; return 5;", 5.0),
    ("relational", "f() < 1; return 5;", 5.0),
    ("negation", "!f(); return 5;", 5.0),
    ("argument", "const z = g(f()); return 5;", 5.0),
    (
        "assigned_to_a_number",
        "const z: number = f(); return 5;",
        5.0,
    ),
    (
        "assigned_to_a_number_then_called",
        "const z: number = f(); z(); return 5;",
        42.0,
    ),
    (
        "void_local_called",
        "const z: void = f(); z(); return 5;",
        42.0,
    ),
    (
        "void_local_used_in_arithmetic",
        "const z: void = f(); const w = z + 1; return 5;",
        5.0,
    ),
];

const DISCARDED_VOID_VALUE_FORMS: &[(&str, &str)] = &[
    ("expression_statement", "f(); return 5;"),
    ("void_local", "const z: void = f(); return 5;"),
    ("sequence", "(f(), 5); return 5;"),
    ("returned_sequence", "return f(), 5;"),
];

const OPTIONAL_WRAPPER_STORE_FORMS: &[(&str, &str, f64, &str)] = &[
    (
        "number_local_over_an_optional_closures",
        "const z: number = f(); return 5;",
        5.0,
        NULLISH_STORE,
    ),
    (
        "void_local_over_an_optional_closure",
        "const z: void = f(); return 5;",
        5.0,
        NULLISH_STORE,
    ),
    (
        "string_local_over_an_optional_closure",
        "const z: string = f(); return 5;",
        5.0,
        NULLISH_STORE,
    ),
    (
        "number_local_over_a_void_closure",
        "const z: number = f(); return 5;",
        5.0,
        VOID_VALUE_USE,
    ),
    (
        "optional_local_over_a_void_closure",
        "const z: number | undefined = f(); return 5;",
        5.0,
        VOID_VALUE_USE,
    ),
];

#[test]
fn a_nested_optional_annotation_still_keeps_the_closure_callable() {
    for (index, (label, body)) in NESTED_OPTIONAL_FORMS.iter().enumerate() {
        assert_initializer_matches_node(
            label,
            &format!("fx11a{index}"),
            &throwing_class(body),
            42.0,
        );
    }
}

#[test]
fn a_nullable_alias_returned_as_a_value_is_refused() {
    for (label, body) in NULLABLE_ALIAS_RETURNED_AS_A_VALUE {
        let source = throwing_class(body);
        let printed = node_output(label, &source, "got()");
        assert!(
            String::from_utf8_lossy(&printed.stdout).contains("Function"),
            "{label}: node --experimental-strip-types must print the function; got:\n{}",
            String::from_utf8_lossy(&printed.stdout)
        );
        assert_refusal(label, &source, THROWING_INITIALIZER);
    }
}

#[test]
fn the_void_value_positions_that_would_not_build_are_refused() {
    for (label, tail, expected) in VOID_VALUE_POSITION_FORMS {
        assert_node_value_and_refusal(label, &void_wrapper("1", tail), *expected, VOID_VALUE_USE);
    }
    for (index, (label, tail)) in DISCARDED_VOID_VALUE_FORMS.iter().enumerate() {
        assert_initializer_matches_node(
            label,
            &format!("fx11b{index}"),
            &void_wrapper("1", tail),
            5.0,
        );
    }
    assert_initializer_matches_node(
        "optional_closure_returns_undefined",
        "fx11b9",
        &ternary_wrapper("number | undefined", "1", "return undefined;", "return 5;"),
        5.0,
    );
}

#[test]
fn an_optional_result_stored_in_a_looser_local_is_refused() {
    for (label, tail, expected, message) in OPTIONAL_WRAPPER_STORE_FORMS {
        let source = if label.ends_with("void_closure") {
            void_wrapper("g() > 0", tail)
        } else {
            optional_wrapper("number | undefined", "g() > 0", tail)
        };
        assert_node_value_and_refusal(label, &source, *expected, message);
    }
    assert_node_value_and_refusal(
        "returned_optional_result",
        &optional_wrapper("number | undefined", "g() > 0", "return f();"),
        5.0,
        NULLISH_RETURN,
    );
    for (index, (label, tail)) in [
        (
            "optional_local",
            "const z: number | undefined = f(); return 5;",
        ),
        ("direct_call", "f(); return 5;"),
        (
            "returned_from_the_optional_closure_itself",
            "const h = (): number | undefined => { return f(); }; h(); return 5;",
        ),
    ]
    .iter()
    .enumerate()
    {
        assert_initializer_matches_node(
            label,
            &format!("fx11c{index}"),
            &optional_wrapper("number | undefined", "g() > 0", tail),
            5.0,
        );
    }
}

#[test]
fn a_sparse_array_is_not_an_iterable() {
    for (label, body, expected) in [
        (
            "sparse_literal",
            "for (const k in [1,,3]) { } return 5;",
            5.0,
        ),
        (
            "sparse_only_hole",
            "for (const k in [,]) { } return 5;",
            5.0,
        ),
        (
            "sparse_local",
            "const xs: number[] = [1,,3]; for (const k in xs) { } return 5;",
            5.0,
        ),
        (
            "sparse_local_of",
            "const xs: number[] = [1,,3]; for (const k of xs) { } return 5;",
            5.0,
        ),
        (
            "sparse_asserted_local",
            "const xs = [1,,3] as number[]; for (const k in xs) { } return 5;",
            5.0,
        ),
    ] {
        assert_node_value_and_refusal(label, &throwing_class(body), expected, UNTYPED_ITERABLE);
    }
    assert_initializer_matches_node(
        "dense_for_in",
        "fx11d",
        &throwing_class("for (const k in [1,2]) { } return 5;"),
        5.0,
    );
    assert_initializer_matches_node(
        "dense_for_of",
        "fx11e",
        &throwing_class("for (const k of [1,2]) { } return 5;"),
        5.0,
    );
}
