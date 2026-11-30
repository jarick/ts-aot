use std::time::{Duration, Instant};

use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};
use ts_aot_test_support::{check_generated_crate, run_generated_crate_output};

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
    let dir = std::env::temp_dir().join(format!("ts_aot_fx_esc8_{}_{label}", std::process::id()));
    std::fs::create_dir(&dir).expect("create the node fixture directory exclusively");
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

fn assert_no_e0416(label: &str, source: &str) -> DriverOutput {
    let out = compile(source);
    assert!(
        !out.diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code.as_str() == "E0416"),
        "{label}: no E0416 may be reported here; got {:?}",
        out.diagnostics
    );
    out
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

fn generated_main(package: &str, export: &str) -> String {
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\n\
         struct NoHost;\nimpl Host for NoHost {{}}\n\n\
         fn main() {{\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    \
         let value = {package}::{export}(&ctx);\n    \
         println!(\"value={{value}}\");\n}}\n"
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
    let output = run_generated_crate_output(package, &rust, &generated_main(package, "got"));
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

fn throwing_class(body: &str) -> String {
    format!(
        "class A {{ x: number = (() => {{ {THROWS} {body} }})(); }}\n\
         export function got(): number {{ try {{ return new A().x; }} catch {{ return 42; }} }}\n"
    )
}

const NON_NULL_ASSERTION_FORMS: &[(&str, &str)] = &[
    ("bang", "const g = (0, f); const h = g!; return h();"),
    (
        "parenthesised",
        "const g = (0, f); const h = (g)!; return h();",
    ),
    (
        "double_parenthesised",
        "const g = (0, f); const h = ((g))!; return h();",
    ),
    ("spaced", "const g = (0, f); const h = g !; return h();"),
    (
        "commented",
        "const g = (0, f); const h = g /* c */!; return h();",
    ),
    (
        "non_breaking_space",
        "const g = (0, f); const h = g\u{00a0}!; return h();",
    ),
    (
        "multi_byte_identifier",
        "const g = (0, f); const \u{0436} = g; const h = (\u{0436})!; return h();",
    ),
    (
        "called_double_parenthesised",
        "const g = (0, f); return ((g))!();",
    ),
    ("called_spaced", "const g = (0, f); return (g) !();"),
    ("called_commented", "const g = (0, f); return g /* c */!();"),
];

const TYPE_ASSERTION_FORMS: &[(&str, &str)] = &[
    (
        "compact_as",
        "const g = (0, f); const h = g as() => number; return h();",
    ),
    (
        "spaced_as",
        "const g = (0, f); const h = g as /* x */\n () =>\n number; return h();",
    ),
    (
        "parenthesised_as",
        "const g = (0, f); const h = (g as () => number); return h();",
    ),
    (
        "non_null_over_as",
        "const g = (0, f); const h = g! as () => number; return h();",
    ),
    (
        "as_over_non_null",
        "const g = (0, f); const h = (g as () => number)!; return h();",
    ),
    (
        "asserted_call",
        "const g = (0, f); return (g as () => number)();",
    ),
];

const ITERATED_TYPE_LOSING_FORMS: &[(&str, &str, &str)] = &[
    (
        "nested_array",
        "const g = (0, f); for (const h of [[g]]) { h(); } return 5;",
        THROWING_INITIALIZER,
    ),
    (
        "spread_array",
        "const g = (0, f); for (const h of [...[g]]) { h(); } return 5;",
        UNTYPED_ITERABLE,
    ),
    (
        "asserted_array",
        "const g = (0, f); for (const h of [g] as (() => number)[]) { h(); } return 5;",
        THROWING_INITIALIZER,
    ),
    (
        "indexed_array",
        "const g = (0, f); for (const h of [g][0]) { h(); } return 5;",
        THROWING_INITIALIZER,
    ),
    (
        "indexed_call",
        "const g = (0, f); return [g][0]();",
        THROWING_INITIALIZER,
    ),
];

const ITERATION_KEEP_FORMS: &[(&str, &str, f64)] = &[
    (
        "plain_closure",
        "const s = (): number => 3; for (const h of [s]) { h(); } return 5;",
        5.0,
    ),
    (
        "plain_throwing_closure",
        "for (const h of [f]) { h(); } return 5;",
        42.0,
    ),
    (
        "variable_array",
        "const xs = [f]; for (const h of xs) { h(); } return 5;",
        42.0,
    ),
    (
        "plain_alias",
        "const g = f; for (const h of [g]) { h(); } return 5;",
        42.0,
    ),
    (
        "typed_empty_array",
        "const xs: (() => number)[] = []; for (const h of xs) { } return 5;",
        5.0,
    ),
    (
        "typed_nested_array",
        "const xs: (() => number)[][] = [[f]]; for (const h of xs) { } return 5;",
        5.0,
    ),
    (
        "for_in_over_a_number_array",
        "for (const k in [1,2]) { } return 5;",
        5.0,
    ),
];

const ITERATION_REFUSED_FORMS: &[(&str, &str, f64, &str)] = &[
    (
        "empty_array",
        "for (const h of []) { } return 5;",
        5.0,
        UNTYPED_ITERABLE,
    ),
    (
        "empty_array_called",
        "for (const h of []) { h(); } return 5;",
        5.0,
        UNTYPED_ITERABLE,
    ),
    (
        "for_in_over_an_array",
        "for (const k in [f]) { const z = k; } return 5;",
        5.0,
        UNTYPED_ITERABLE,
    ),
    (
        "for_in_over_an_object",
        "for (const k in { a: 1 }) { const z = k; } return 5;",
        5.0,
        UNTYPED_ITERABLE,
    ),
    (
        "nested_array_called",
        "const s = (): number => 3; for (const h of [[s]]) { h(); } return 5;",
        42.0,
        UNTYPED_ITERABLE,
    ),
    (
        "nested_throwing_array_called",
        "for (const h of [[f]]) { h(); } return 5;",
        42.0,
        UNTYPED_ITERABLE,
    ),
    (
        "nested_array_bound",
        "const s = (): number => 3; for (const h of [[s]]) { const z = h; } return 5;",
        5.0,
        UNTYPED_ITERABLE,
    ),
    (
        "sequence_iterable",
        "const g = (0, f); for (const h of (0, [g])) { h(); } return 5;",
        42.0,
        THROWING_INITIALIZER,
    ),
    (
        "sequence_indexed_call",
        "const g = (0, f); return (0, [g])[0]();",
        42.0,
        THROWING_INITIALIZER,
    ),
];

const ANNOTATED_NON_NULL_ASSERTION_FORMS: &[(&str, &str)] = &[
    (
        "annotated_as_alias",
        "const g: () => number = (0, f); const h = g as () => number; return h();",
    ),
    (
        "annotated_as_call",
        "const g: () => number = (0, f); return (g as () => number)();",
    ),
    (
        "annotated_as_parenthesised",
        "const g: () => number = (0, f); const h = (g as () => number); return h();",
    ),
    (
        "annotated_compact_as",
        "const g: () => number = (0, f); const h = (g as() => number); return h();",
    ),
    (
        "annotated_bang",
        "const g: () => number = (0, f); const h = g!; return h();",
    ),
    (
        "annotated_bang_call",
        "const g: () => number = (0, f); return g!();",
    ),
    (
        "annotated_closure_alias",
        "const g: () => number = f; const h = g as () => number; return h();",
    ),
    (
        "nullable_as_alias",
        "const g: (() => number) | null = f; const h = g as () => number; return h();",
    ),
    (
        "nullable_bang_alias",
        "const g: (() => number) | null = f; const h = g!; return h();",
    ),
    (
        "nullable_bang_call",
        "const g: (() => number) | null = f; return g!();",
    ),
    (
        "nullable_as_call",
        "const g: (() => number) | null = f; return (g as () => number)();",
    ),
    (
        "nullable_bang_as_call",
        "const g: (() => number) | null = f; return (g! as () => number)();",
    ),
];

const TERNARY_PRELUDE: &str = "function g(): number { return 5; }\n";

#[test]
fn a_non_null_assertion_is_detected_through_any_trivia() {
    for (label, body) in NON_NULL_ASSERTION_FORMS {
        assert_node_value_and_refusal(label, &throwing_class(body), 42.0, THROWING_INITIALIZER);
    }
}

#[test]
fn a_type_assertion_that_names_a_type_keeps_node_s_value() {
    for (label, body) in TYPE_ASSERTION_FORMS {
        assert_initializer_matches_node(
            label,
            &format!("fx_esc8_{label}"),
            &throwing_class(body),
            42.0,
        );
    }
}

#[test]
fn a_type_assertion_that_names_a_type_never_reports_e0416() {
    let source =
        throwing_class("const g = (0, f); const h = g as unknown as () => number; return h();");
    assert_no_e0416("unknown_chain", &source);
    let source = "export function got(): number { const f = (): number => { throw 1; }; \
         const g = (0, f); const h = g as unknown as () => number; return h(); }\n";
    assert_no_e0416("unknown_chain_function", source);
}

#[test]
fn a_non_null_assertion_over_a_non_nullable_typed_closure_still_throws_at_runtime() {
    let source = "export function got(): number { const f = (): number => { throw 1; }; \
         const g: () => number = f; return g!(); }\n";
    let node = node_output("non_nullable_typed_closure", source, "got()");
    assert!(
        !node.status.success(),
        "node --experimental-strip-types must throw here; got stdout:\n{}",
        String::from_utf8_lossy(&node.stdout)
    );
    let out = assert_no_e0416("non_nullable_typed_closure", source);
    let rust = out.rust_source.expect("rust_source");
    check_generated_crate("fx_esc8_non_nullable_typed_closure", &rust);
    let output = run_generated_crate_output(
        "fx_esc8_non_nullable_typed_closure",
        &rust,
        &generated_main("fx_esc8_non_nullable_typed_closure", "got"),
    );
    assert!(
        !output.status.success(),
        "the generated crate must panic like node; got stdout:\n{}",
        String::from_utf8_lossy(&output.stdout)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("panicked at"),
        "the generated program must fail by panicking inside `got()`, not by failing to build; \
         got stderr:\n{stderr}"
    );
}

#[test]
fn iterating_a_nested_spread_asserted_or_indexed_alias_is_refused() {
    for (label, body, message) in ITERATED_TYPE_LOSING_FORMS {
        assert_node_value_and_refusal(label, &throwing_class(body), 42.0, message);
    }
}

#[test]
fn the_iteration_keep_forms_that_build_keep_their_node_values() {
    for (label, body, expected) in ITERATION_KEEP_FORMS {
        assert_initializer_matches_node(
            label,
            &format!("fx_esc8_keep_{label}"),
            &throwing_class(body),
            *expected,
        );
    }
}

#[test]
fn the_iteration_forms_with_an_untyped_iterable_are_refused() {
    for (label, body, expected, message) in ITERATION_REFUSED_FORMS {
        assert_node_value_and_refusal(label, &throwing_class(body), *expected, message);
    }
}

#[test]
fn an_annotated_non_nullable_alias_keeps_its_static_type() {
    for (label, body) in ANNOTATED_NON_NULL_ASSERTION_FORMS {
        assert_initializer_matches_node(
            label,
            &format!("fx_esc8_annotated_{label}"),
            &throwing_class(body),
            42.0,
        );
    }
}

const ANNOTATED_ALIASES_THAT_WOULD_NOT_BUILD: &[(&str, &str)] = &[
    (
        "union_as_alias",
        "const g: (() => number) | number = f; const h = g as () => number; return h();",
    ),
    (
        "union_bang_alias",
        "const g: (() => number) | number = f; const h = g!; return h();",
    ),
];

#[test]
fn the_annotated_aliases_that_would_not_build_are_refused() {
    for (label, body) in ANNOTATED_ALIASES_THAT_WOULD_NOT_BUILD {
        assert_node_value_and_refusal(label, &throwing_class(body), 42.0, THROWING_INITIALIZER);
    }
    let source = throwing_class("const g: () => number = (0, f); return g!;");
    let printed = node_output("returned_bang", &source, "got()");
    assert!(
        String::from_utf8_lossy(&printed.stdout).contains("Function"),
        "returned_bang: node --experimental-strip-types must print the function; got:\n{}",
        String::from_utf8_lossy(&printed.stdout)
    );
    assert_refusal("returned_bang", &source, THROWING_INITIALIZER);
}

fn ternary_wrapper(return_type: &str, condition: &str, branches: &str, tail: &str) -> String {
    format!(
        "{TERNARY_PRELUDE}class A {{ x: number = ((): number => {{ const c = {condition}; const f = c ? \
         ((): {return_type} => {{ {branches} }}) : ((): {return_type} => {{ {branches} }}); {tail} }})(); }}\n\
         export function got(): number {{ try {{ return new A().x; }} catch {{ return 42; }} }}\n"
    )
}

const RET_MISMATCH: &str = "returns a value its annotated return type cannot hold";
const VOID_VALUE_USE: &str =
    "the value of that closure is used even though its return type is `void`";

const TERNARY_KEEP_FORMS: &[(&str, &str, &str, &str, &str)] = &[
    (
        "void_constant",
        "void",
        "1",
        "try { g(); } catch { }",
        "f(); return 5;",
    ),
    (
        "void_dynamic",
        "void",
        "g() > 0",
        "try { g(); } catch { }",
        "f(); return 5;",
    ),
    (
        "void_returning_branches",
        "void",
        "1",
        "try { return g(); } catch { return 4; }",
        "return 5;",
    ),
    (
        "union_constant",
        "number | void",
        "1",
        "try { return g(); } catch { return 4; }",
        "return 5;",
    ),
    (
        "union_dynamic",
        "number | void",
        "g() > 0",
        "try { return g(); } catch { return 4; }",
        "return 5;",
    ),
    (
        "union_value_less_branches",
        "number | void",
        "1",
        "try { g(); } catch { }",
        "return 5;",
    ),
    (
        "string_returns_strings",
        "string",
        "1",
        "try { return \"a\"; } catch { return \"b\"; }",
        "return 5;",
    ),
    (
        "boolean_returns_booleans",
        "boolean",
        "1",
        "try { return true; } catch { return false; }",
        "return 5;",
    ),
];

const TERNARY_REFUSED_FORMS: &[(&str, &str, &str, &str, &str, f64, &str)] = &[
    (
        "void_value_used",
        "void",
        "1",
        "try { return g(); } catch { return 4; }",
        "return f();",
        5.0,
        VOID_VALUE_USE,
    ),
    (
        "void_value_returned_dynamically",
        "void",
        "g() > 0",
        "try { return g(); } catch { return 4; }",
        "return f();",
        5.0,
        VOID_VALUE_USE,
    ),
    (
        "string_returns_numbers",
        "string",
        "1",
        "try { return g(); } catch { return 4; }",
        "return 5;",
        5.0,
        RET_MISMATCH,
    ),
    (
        "string_returns_numbers_dynamically",
        "string",
        "g() > 0",
        "try { return g(); } catch { return 4; }",
        "return 5;",
        5.0,
        RET_MISMATCH,
    ),
    (
        "number_returns_strings",
        "number",
        "1",
        "try { return \"a\"; } catch { return \"b\"; }",
        "return 5;",
        5.0,
        RET_MISMATCH,
    ),
    (
        "void_result_used",
        "void",
        "1",
        "try { return g(); } catch { return 4; }",
        "return f() + 1;",
        6.0,
        VOID_VALUE_USE,
    ),
];

const ASSERTION_REFUSED_FORMS: &[(&str, &str)] = &[
    (
        "non_nullable_call_on_a_union_alias",
        "const g: (() => number) | number = f; return g!();",
    ),
    (
        "asserted_call_on_a_union_alias",
        "const g: (() => number) | number = f; return (g as () => number)();",
    ),
];

const TERNARY_DISCARDED_FORMS: &[(&str, &str, &str, &str, &str)] = &[
    (
        "void_assigned_to_a_void_local",
        "void",
        "1",
        "try { g(); } catch { }",
        "const z: void = f(); return 5;",
    ),
    (
        "void_discarded_in_a_sequence",
        "void",
        "1",
        "try { g(); } catch { }",
        "(f(), 5); return 5;",
    ),
    (
        "void_discarded_before_a_return",
        "void",
        "1",
        "try { g(); } catch { }",
        "return f(), 5;",
    ),
    (
        "optional_returns_undefined",
        "number | undefined",
        "1",
        "return undefined;",
        "return 5;",
    ),
];

#[test]
fn the_ternary_wrappers_whose_void_value_is_discarded_keep_their_node_values() {
    for (label, return_type, condition, branches, tail) in TERNARY_DISCARDED_FORMS {
        assert_initializer_matches_node(
            label,
            &format!("fx_esc8_ternary_discarded_{label}"),
            &ternary_wrapper(return_type, condition, branches, tail),
            5.0,
        );
    }
}

#[test]
fn an_assertion_that_cannot_be_called_keeps_its_refusal() {
    for (label, body) in ASSERTION_REFUSED_FORMS {
        assert_node_value_and_refusal(label, &throwing_class(body), 42.0, THROWING_INITIALIZER);
    }
}

#[test]
fn the_ternary_wrappers_that_build_keep_their_node_values() {
    for (label, return_type, condition, branches, tail) in TERNARY_KEEP_FORMS {
        assert_initializer_matches_node(
            label,
            &format!("fx_esc8_ternary_keep_{label}"),
            &ternary_wrapper(return_type, condition, branches, tail),
            5.0,
        );
    }
}

#[test]
fn the_ternary_wrappers_that_would_not_build_are_refused() {
    for (label, return_type, condition, branches, tail, expected, message) in TERNARY_REFUSED_FORMS
    {
        let source = ternary_wrapper(return_type, condition, branches, tail);
        let printed = node_number(label, &source, "got()");
        assert_eq!(
            printed, *expected,
            "{label}: node --experimental-strip-types must print {expected}"
        );
        assert_refusal(label, &source, message);
    }
}

#[test]
fn a_constant_ternary_over_annotated_closures_keeps_node_s_value() {
    let source = format!(
        "{TERNARY_PRELUDE}class A {{ x: number = ((): number => {{ const c = 1; const f = c ? \
         ((): number => {{ try {{ return g(); }} catch {{ return 4; }} }}) : \
         ((): number => {{ try {{ return g(); }} catch {{ return 6; }} }}); return f(); }})(); }}\n\
         export function got(): number {{ try {{ return new A().x; }} catch {{ return 42; }} }}\n"
    );
    assert_initializer_matches_node("constant_ternary", "fx_esc8_constant_ternary", &source, 5.0);
}

#[test]
fn a_dynamic_ternary_over_annotated_closures_keeps_node_s_value() {
    let source = format!(
        "{TERNARY_PRELUDE}class A {{ x: number = ((): number => {{ const c = g() > 0; const f = c ? \
         ((): number => {{ try {{ return g(); }} catch {{ return 4; }} }}) : \
         ((): number => {{ try {{ return g(); }} catch {{ return 6; }} }}); return f(); }})(); }}\n\
         export function got(): number {{ try {{ return new A().x; }} catch {{ return 42; }} }}\n"
    );
    assert_initializer_matches_node("dynamic_ternary", "fx_esc8_dynamic_ternary", &source, 5.0);
}

#[test]
fn an_annotated_closure_inside_an_untyped_arrow_is_still_refused() {
    let source = format!(
        "{TERNARY_PRELUDE}class A {{ x: number = (() => {{ const c = 1; const f = c ? \
         ((): number => {{ try {{ return g(); }} catch {{ return 4; }} }}) : \
         ((): number => {{ try {{ return g(); }} catch {{ return 6; }} }}); return f(); }})(); }}\n\
         export function got(): number {{ try {{ return new A().x; }} catch {{ return 42; }} }}\n"
    );
    let out = compile(&source);
    let diagnostic = e0416(&out, "annotated_closure_in_untyped_arrow");
    assert!(
        diagnostic
            .message
            .contains("declares a closure whose return type cannot be inferred"),
        "the untyped enclosing arrow must be reported as such; got: {}",
        diagnostic.message
    );
    assert!(
        out.rust_source.is_none(),
        "a refused source must not emit rust; got:\n{}",
        out.rust_source.unwrap_or_default()
    );
}

fn nested_array_source(depth: usize, element: &str) -> String {
    let open = "[".repeat(depth);
    let close = "]".repeat(depth);
    format!(
        "class A {{ x: number = (() => {{ const f = (): number => {{ throw 1; }}; \
         const g = {open}{element}{close}; return 5; }})(); }}\n\
         export function got(): number {{ try {{ return new A().x; }} catch {{ return 42; }} }}\n"
    )
}

fn compile_bounded(source: &str, limit: Duration) -> Duration {
    let owned = source.to_owned();
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let start = Instant::now();
        let out = compile(&owned);
        let _ = sender.send((out, start.elapsed()));
    });
    let Ok((out, elapsed)) = receiver.recv_timeout(limit) else {
        panic!("the field-initializer walk must finish within {limit:?}; it did not");
    };
    assert!(
        !out.has_errors(),
        "an array holding an uncalled throwing closure must stay typable; got {:?}",
        out.diagnostics
    );
    elapsed
}

fn median_compile(source: &str, runs: usize, limit: Duration) -> Duration {
    let mut samples: Vec<Duration> = (0..runs).map(|_| compile_bounded(source, limit)).collect();
    samples.sort_unstable();
    samples[samples.len() / 2]
}

#[test]
fn the_field_initializer_walk_stays_within_the_parsers_own_scaling() {
    let depth = 40_usize;
    let throwing = median_compile(&nested_array_source(depth, "f"), 5, Duration::from_secs(20));
    let control = median_compile(&nested_array_source(depth, "1"), 5, Duration::from_secs(20));
    println!("depth {depth}: throwing {throwing:?}; control {control:?}");
    assert!(
        throwing < Duration::from_secs(5),
        "depth {depth} must stay well below the 20 s budget; took {throwing:?}"
    );
    let ratio = throwing.as_secs_f64() / control.as_secs_f64().max(1e-6);
    assert!(
        ratio < 5.0,
        "scanning a nested array of throwing closures must cost about as much as scanning the \
         same nested array without them (measured {throwing:?} against {control:?}, ratio \
         {ratio:.2}); a traversal that revisits the nested values would blow this ratio up"
    );
}
