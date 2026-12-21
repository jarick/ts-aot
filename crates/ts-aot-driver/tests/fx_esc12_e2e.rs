use std::sync::atomic::{AtomicU64, Ordering};

use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};
use ts_aot_test_support::run_generated_crate_output;

static NODE_FIXTURE_COUNTER: AtomicU64 = AtomicU64::new(0);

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
    let counter = NODE_FIXTURE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_fx_esc12_{}_{}_{}",
        std::process::id(),
        label,
        counter
    ));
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

fn assert_node_value_and_refusal(label: &str, source: &str, expected: f64, message: &str) {
    let printed = node_number(label, source, "got()");
    assert_eq!(
        printed, expected,
        "{label}: node --experimental-strip-types must print {expected}"
    );
    assert_refusal(label, source, message);
}

fn function_body(body: &str) -> String {
    format!(
        "{FUNCTION_PRELUDE}export function got(): number {{ try {{ {body} }} catch {{ return 42; }} }}\n"
    )
}

const PRELUDE: &str = "function g(): number { return 5; }\n";
const THROWS: &str = "const f = (): number => { throw 7; };";
const NULLISH_STORE: &str = "cannot hold `undefined`";
const UNREPRESENTABLE: &str = "cannot be represented in Rust";
const NOT_CALLABLE: &str = "calls a value that is not a function";
const NOT_A_CONSTRUCTOR: &str = "constructs a value that is not a constructor";
const CONSTRUCTS_CALL_RESULT: &str = "constructs the result of a call";
const STRING_KEYED_CALLEE: &str = "calls a member through a string key";
const OPTIONAL_INDEXED_CALLEE: &str = "calls through an optional index";
const INDEXED_NULLISH_CALLEE: &str = "calls an index of a value that may be nullish";
const ARRAY_ELEMENT_MISMATCH: &str = "declared element type";
const UNTYPED_CALLEE: &str = "calls a local whose value the AOT frontend cannot type";
const UNRESOLVED_GLOBAL: &str = "calls a name the AOT frontend cannot resolve to a function";

fn optional_wrapper(return_type: &str, condition: &str, tail: &str) -> String {
    format!(
        "{PRELUDE}class A {{ x: number = ((): number => {{ const c = {condition}; const f = c ? \
         ((): {return_type} => {{ return 5; }}) : ((): {return_type} => {{ return 5; }}); {tail} }})(); }}\n\
         export function got(): number {{ try {{ return new A().x; }} catch {{ return 42; }} }}\n"
    )
}

fn undefined_wrapper(tail: &str) -> String {
    format!(
        "{PRELUDE}class A {{ x: number = ((): number => {{ const c = g() > 0; const f = c ? \
         ((): number | undefined => undefined) : ((): number | undefined => undefined); {tail} }})(); }}\n\
         export function got(): number {{ try {{ return new A().x; }} catch {{ return 42; }} }}\n"
    )
}

fn aliased_wrapper(alias: &str) -> String {
    format!(
        "type T = {alias};\n\
         {PRELUDE}class A {{ x: number = ((): number => {{ const c = g() > 0; const f = c ? \
         ((): number | undefined => {{ return 5; }}) : ((): number | undefined => {{ return 5; }}); \
         const z: T = f(); return 5; }})(); }}\n\
         export function got(): number {{ try {{ return new A().x; }} catch {{ return 42; }} }}\n"
    )
}

fn throwing_class(body: &str) -> String {
    format!(
        "class A {{ x: number = (() => {{ {THROWS} {body} }})(); }}\n\
         export function got(): number {{ try {{ return new A().x; }} catch (e) {{ return e === 7 ? 42 : 0; }} }}\n"
    )
}

fn plain_class(body: &str, annotated: bool) -> String {
    let head = if annotated {
        "((): number =>"
    } else {
        "(() =>"
    };
    format!(
        "class A {{ x: number = {head} {{ const f = (): number => 5; {body} }})(); }}\n\
         export function got(): number {{ try {{ return new A().x; }} catch {{ return 42; }} }}\n"
    )
}

fn single_closure_wrapper(return_type: &str, tail: &str) -> String {
    format!(
        "{PRELUDE}class A {{ x: number = ((): number => {{ const f = ((): {return_type} => {{ \
         return 5; }}); {tail} }})(); }}\n\
         export function got(): number {{ try {{ return new A().x; }} catch {{ return 42; }} }}\n"
    )
}

fn annotated_throwing_class(body: &str) -> String {
    format!(
        "class A {{ x: number = ((): number => {{ {THROWS} {body} }})(); }}\n\
         export function got(): number {{ try {{ return new A().x; }} catch (e) {{ return e === 7 ? 42 : 0; }} }}\n"
    )
}

const ADMITTED_OPTIONAL_STORES: &[(&str, &str)] = &[
    (
        "declared_undefined_only",
        "const z: number | undefined = f(); return 5;",
    ),
    (
        "declared_undefined_and_null",
        "const z: number | undefined | null = f(); return 5;",
    ),
    (
        "declared_null_and_undefined",
        "const z: number | null | undefined = f(); return 5;",
    ),
];

const INCOMPATIBLE_OPTIONAL_STORES: &[(&str, &str)] = &[
    (
        "declared_string",
        "const z: number | string = f(); return 5;",
    ),
    ("declared_plain_number", "const z: number = f(); return 5;"),
    (
        "declared_null_only",
        "const z: number | null = f(); return 5;",
    ),
    (
        "declared_union_with_a_string",
        "const z: number | string | undefined = f(); return 5;",
    ),
    (
        "declared_union_with_a_boolean",
        "const z: number | undefined | boolean = f(); return 5;",
    ),
    (
        "declared_union_with_a_null_and_a_boolean",
        "const z: number | undefined | null | boolean = f(); return 5;",
    ),
];

const NULL_RETURNING_ACCEPTS: &[(&str, &str, &str)] = &[
    (
        "null_source_null",
        "number | null",
        "const z: number | null = f(); return 5;",
    ),
    (
        "null_source_null_and_undefined",
        "number | null",
        "const z: number | null | undefined = f(); return 5;",
    ),
];

const SHARED_OPTIONAL_SOURCES: &[(&str, &str, &str, &str)] = &[
    (
        "null_source_undefined_target",
        "number | null",
        "const z: number | undefined = f(); return 5;",
        "cannot hold `null`",
    ),
    (
        "undefined_source_null_target",
        "number | undefined",
        "const z: number | null = f(); return 5;",
        "cannot hold `undefined`",
    ),
];

const NULL_RETURNING_REFUSALS: &[(&str, &str, &str, &str)] = &[
    (
        "null_source_union_with_a_string",
        "number | null",
        "const z: number | string | undefined = f(); return 5;",
        "cannot hold `null`",
    ),
    (
        "null_source_plain_number",
        "number | null",
        "const z: number = f(); return 5;",
        "cannot hold `null`",
    ),
    (
        "tuple_source_plain_number",
        "[number]",
        "const z: number = f(); return 5;",
        "cannot be represented in Rust",
    ),
];

const NON_NULLISH_UNION_REFUSALS: &[(&str, &str, &str, &str)] = &[
    (
        "union_with_a_string_plain_number",
        "number | string",
        "const z: number = f(); return 5;",
        "cannot be represented in Rust",
    ),
    (
        "union_with_a_string_undefined_target",
        "number | string",
        "const z: number | string | undefined = f(); return 5;",
        "cannot be represented in Rust",
    ),
    (
        "tuple_or_number_plain_number",
        "[number] | number",
        "const z: number = f(); return 5;",
        "cannot be represented in Rust",
    ),
    (
        "tuple_or_number_undefined_target",
        "[number] | number",
        "const z: number | string | undefined = f(); return 5;",
        "cannot be represented in Rust",
    ),
];

const INLINE_OPTIONAL_CALLS: &[(&str, &str)] = &[
    (
        "nested_non_null_assertion",
        "const g: ((() => number) | null) | undefined = f; return g!();",
    ),
    (
        "nested_type_assertion",
        "const g: ((() => number) | null) | undefined = f; return (g as () => number)();",
    ),
    (
        "flat_non_null_assertion",
        "const g: (() => number) | null | undefined = f; return g!();",
    ),
    (
        "flat_type_assertion",
        "const g: (() => number) | null | undefined = f; return (g as () => number)();",
    ),
];

const ADMITTED_ALIASES: &[&str] = &["number | undefined", "number | undefined | null"];

const INCOMPATIBLE_ALIASES: &[&str] = &[
    "number | string | undefined",
    "number | undefined | boolean",
    "number | undefined | null | boolean",
];

const CALLED_ASSERTION_FORMS: &[(&str, &str)] = &[
    (
        "non_null_call",
        "const g: (() => number) | null = f; return g!();",
    ),
    (
        "type_assertion_call",
        "const g: (() => number) | null = f; return (g as () => number)();",
    ),
    (
        "non_null_over_assertion",
        "const g: (() => number) | null = f; return (g! as () => number)();",
    ),
    (
        "assertion_over_non_null",
        "const g: (() => number) | null = f; return (g as () => number)!();",
    ),
    (
        "aliased_non_null_call",
        "const g: (() => number) | null = f; const h = g!; return h();",
    ),
    (
        "aliased_type_assertion_call",
        "const g: (() => number) | null = f; const h = g as () => number; return h();",
    ),
    (
        "local_call",
        "const g: (() => number) | null = f; const z = (g as () => number)(); return z;",
    ),
    (
        "nested_function_call",
        "const g: (() => number) | null = f; function h(): number { return g!(); } return h();",
    ),
    (
        "indexed_non_null_call",
        "const g: (() => number) | null = f; const arr: ((() => number) | null)[] = [g]; return arr[0]!();",
    ),
];

const ASSERTION_CALL_STATEMENT_FORMS: &[(&str, &str)] = &[
    (
        "sequence_discarded_first",
        "const g: (() => number) | null = f; (0, g!()); return 5;",
    ),
    (
        "sequence_discarded_last",
        "const g: (() => number) | null = f; (g!(), 1); return 5;",
    ),
    (
        "ternary_condition",
        "const g: (() => number) | null = f; true ? g!() : 0; return 5;",
    ),
    (
        "logical_and",
        "const g: (() => number) | null = f; g!() && 1; return 5;",
    ),
    (
        "coalesce",
        "const g: (() => number) | null = f; g!() ?? 1; return 5;",
    ),
    (
        "template",
        "const g: (() => number) | null = f; `${g!()}`; return 5;",
    ),
    (
        "typeof",
        "const g: (() => number) | null = f; typeof g!(); return 5;",
    ),
    (
        "void",
        "const g: (() => number) | null = f; void g!(); return 5;",
    ),
    (
        "asserted",
        "const g: (() => number) | null = f; (g!()) as number; return 5;",
    ),
    (
        "assigned",
        "const g: (() => number) | null = f; let x = 0; x = g!(); return 5;",
    ),
];

const OPERAND_ASSERTION_CALLS: &[(&str, &str)] = &[
    (
        "added_call",
        "const g: (() => number) | null = f; return (g as () => number)() + 1;",
    ),
    (
        "ternary_condition_call",
        "const g: (() => number) | null = f; return (g as () => number)() ? 1 : 2;",
    ),
    (
        "parenthesised_added_call",
        "const g: (() => number) | null = f; return ((g as () => number)()) + 1;",
    ),
    (
        "reversed_added_call",
        "const g: (() => number) | null = f; return 1 + (g as () => number)();",
    ),
    (
        "multiplied_call",
        "const g: (() => number) | null = f; return (g as () => number)() * 2;",
    ),
    (
        "argument_call",
        "const g: (() => number) | null = f; return Math.max((g as () => number)(), 0);",
    ),
    (
        "ternary_branch_call",
        "const g: (() => number) | null = f; return g ? g!() : 0;",
    ),
    (
        "non_null_added_call",
        "const g: (() => number) | null = f; return g!() + 1;",
    ),
    (
        "aliased_non_null_added_call",
        "const g: (() => number) | null = f; const h = g!; return h() + 1;",
    ),
];

const NOT_CALLABLE_UNANNOTATED_FORMS: &[(&str, &str, &str)] = &[
    (
        "double_call",
        "const g: (() => number) | null = f; return g!()();",
        NOT_CALLABLE,
    ),
    (
        "as_double_call",
        "const g: (() => number) | null = f; return (g as () => number)()();",
        NOT_CALLABLE,
    ),
    (
        "new_assertion",
        "const g: (() => number) | null = f; return new (g!()) as number;",
        CONSTRUCTS_CALL_RESULT,
    ),
    (
        "plus_before_an_unannotated_return",
        "const g: (() => number) | null = f; return g!() + 1;",
        NOT_CALLABLE,
    ),
];

const NOT_CALLABLE_ANNOTATED_FORMS: &[(&str, &str, &str)] = &[
    (
        "double_call",
        "const g: (() => number) | null = f; return g!()();",
        NOT_CALLABLE,
    ),
    (
        "as_double_call",
        "const g: (() => number) | null = f; return (g as () => number)()();",
        NOT_CALLABLE,
    ),
    (
        "new_assertion",
        "const g: (() => number) | null = f; return new (g!()) as number;",
        CONSTRUCTS_CALL_RESULT,
    ),
];

const NOT_CALLABLE_UNION_CALLS: &[(&str, &str)] = &[(
    "union_alias_call",
    "const g: (() => number) | number = f; return g!();",
)];

const UNREPRESENTABLE_STORES: &[(&str, &str, &str)] = &[
    (
        "union_same_type",
        "number | string",
        "const z: number | string = f(); return 5;",
    ),
    (
        "tuple_same_type",
        "[number]",
        "const z: [number] = f(); return 5;",
    ),
];

const FUNCTION_PRELUDE: &str = "function f(): number { return 5; }\n";

const NOT_CALLABLE_BODY_FORMS: &[(&str, &str, f64, &str)] = &[
    (
        "double_call",
        "const g: (() => number) | null = f; return g!()();",
        42.0,
        NOT_CALLABLE,
    ),
    (
        "as_double_call",
        "const g: (() => number) | null = f; return (g as () => number)()();",
        42.0,
        NOT_CALLABLE,
    ),
    (
        "union_call",
        "const g: (() => number) | number = f; return g!();",
        5.0,
        NOT_CALLABLE,
    ),
    (
        "optional_chain_double_call",
        "const g: (() => number) | null = f; return g?.()();",
        42.0,
        NOT_CALLABLE,
    ),
    (
        "new_of_a_call_result",
        "const g: (() => number) | null = f; return new (g!()) as number;",
        42.0,
        CONSTRUCTS_CALL_RESULT,
    ),
];

const NOT_CALLABLE_CALLEE_FORMS: &[(&str, &str, f64, &str)] = &[
    (
        "local_number",
        "const g = 5; return g();",
        42.0,
        NOT_CALLABLE,
    ),
    (
        "indexed_number_array",
        "const arr: number[] = [1, 2]; return arr[0]();",
        42.0,
        NOT_CALLABLE,
    ),
    (
        "optional_indexed_function_array",
        "const a: ((() => number)[] | null) = [f]; return a?.[0]();",
        5.0,
        OPTIONAL_INDEXED_CALLEE,
    ),
];

const MODULE_LEVEL_NOT_CALLABLE_CALLEE: &str = "function f(): (() => number) { return () => 5; }\n\
     const r = ((): number => { try { const g: (() => number) | null = f; return g!()(); } catch { \
     return 42; } })();\nexport function got(): number { return r; }\n";

const MODULE_LEVEL_NOT_CALLABLE_GLOBAL: &str = "const g = 5;\n\
     const r = ((): number => { try { return g(); } catch { return 42; } })();\n\
     export function got(): number { return r; }\n";

const MIXED_NULLISH_KIND_TAIL: &str = "const z: number | null = f(); return z === null ? 1 : 2;";
const UNBUILDABLE_NULLISH_TAIL: &str = "const z: number = f(); return 5;";
const WRONG_VALUE_NOT_UNBUILDABLE: &str = "cannot be represented correctly";
const VOID_VALUE_USE: &str =
    "the value of that closure is used even though its return type is `void`";

const DEBT_VOID_RETURN: &str = "function g(): number { return 5; }\n\
     class A { x: number = ((): number => { const c = g() > 0; const f = c ? ((): undefined => \
     undefined) : ((): undefined => undefined); const z: number | undefined = f(); return 5; \
     })(); }\nexport function got(): number { try { return new A().x; } catch { return 42; } }\n";

const DEBT_CONSTRUCTED_CALL: &str = "class C { x: number = 1; }\n\
     function mk(): typeof C { return C; }\n\
     export function got(): number { try { return new (mk())().x; } catch { return 42; } }\n";

const CALLABLE_BODY_FORMS: &[(&str, &str)] = &[
    (
        "direct_call",
        "const g: (() => number) | null = f; return g!();",
    ),
    (
        "asserted_call",
        "const g: (() => number) | null = f; return (g as () => number)();",
    ),
    ("plain_call", "return f();"),
];

const LITERAL_SNIPPETS: &[(&str, &str, &str)] = &[
    (
        "literal_null_union_with_a_string",
        "const f = (): number | null => null; const z: number | string | undefined = f();",
        "P0019",
    ),
    (
        "literal_null_plain_number",
        "const f = (): number | null => null; const z: number = f();",
        "P0018",
    ),
    (
        "literal_null_into_an_undefined_only_target",
        "const f = (): number | null => null; const z: number | undefined = f();",
        "P0019",
    ),
    (
        "literal_undefined_into_a_null_only_target",
        "const f = (): number | undefined => undefined; const z: number | null = f();",
        "P0019",
    ),
];

#[test]
fn a_declared_type_that_admits_the_optional_result_is_accepted() {
    for (index, (label, tail)) in ADMITTED_OPTIONAL_STORES.iter().enumerate() {
        assert_initializer_matches_node(
            label,
            &format!("fx12a{index}"),
            &optional_wrapper("number | undefined", "g() > 0", tail),
            5.0,
        );
    }
    for (label, tail) in INCOMPATIBLE_OPTIONAL_STORES {
        assert_node_value_and_refusal(
            label,
            &optional_wrapper("number | undefined", "g() > 0", tail),
            5.0,
            NULLISH_STORE,
        );
    }
}

#[test]
fn an_inline_call_over_a_nested_optional_is_accepted() {
    for (index, (label, body)) in INLINE_OPTIONAL_CALLS.iter().enumerate() {
        assert_initializer_matches_node(
            label,
            &format!("fx12b{index}"),
            &throwing_class(body),
            42.0,
        );
    }
}

#[test]
fn a_declared_alias_admits_only_the_unions_the_emitter_can_represent() {
    for (index, alias) in ADMITTED_ALIASES.iter().enumerate() {
        assert_initializer_matches_node(
            &format!("fx12c{index}"),
            &format!("fx12c{index}"),
            &aliased_wrapper(alias),
            5.0,
        );
    }
    for (index, alias) in INCOMPATIBLE_ALIASES.iter().enumerate() {
        assert_node_value_and_refusal(
            &format!("fx12c_refused_{index}"),
            &aliased_wrapper(alias),
            5.0,
            NULLISH_STORE,
        );
    }
}

#[test]
fn a_null_returning_wrapper_is_checked_against_the_declared_type() {
    for (index, (label, return_type, tail)) in NULL_RETURNING_ACCEPTS.iter().enumerate() {
        assert_initializer_matches_node(
            label,
            &format!("fx12e{index}"),
            &optional_wrapper(return_type, "g() > 0", tail),
            5.0,
        );
    }
    for (label, return_type, tail, expected) in NULL_RETURNING_REFUSALS {
        assert_node_value_and_refusal(
            label,
            &optional_wrapper(return_type, "g() > 0", tail),
            5.0,
            expected,
        );
    }
}

#[test]
fn a_mismatched_nullish_kind_is_refused_wherever_the_value_is_stored() {
    for (label, return_type, tail, expected) in SHARED_OPTIONAL_SOURCES {
        assert_node_value_and_refusal(
            &format!("{label}_ternary"),
            &optional_wrapper(return_type, "g() > 0", tail),
            5.0,
            expected,
        );
    }
}

#[test]
fn a_source_the_emitter_cannot_represent_is_refused_even_when_the_declared_type_matches() {
    for (label, return_type, tail) in UNREPRESENTABLE_STORES {
        assert_node_value_and_refusal(
            &format!("{label}_ternary"),
            &optional_wrapper(return_type, "g() > 0", tail),
            5.0,
            UNREPRESENTABLE,
        );
        assert_node_value_and_refusal(
            &format!("{label}_single"),
            &single_closure_wrapper(return_type, tail),
            5.0,
            UNREPRESENTABLE,
        );
    }
}

#[test]
fn a_call_of_a_value_that_is_not_callable_is_refused_in_a_function_body() {
    for (label, body, expected, message) in NOT_CALLABLE_BODY_FORMS {
        assert_node_value_and_refusal(label, &function_body(body), *expected, message);
    }
}

#[test]
fn an_ordinary_function_body_still_builds() {
    for (index, (label, body)) in CALLABLE_BODY_FORMS.iter().enumerate() {
        assert_initializer_matches_node(label, &format!("fx12i{index}"), &function_body(body), 5.0);
    }
}

#[test]
fn an_assertion_call_keeps_working_in_every_position() {
    for (index, (label, body)) in CALLED_ASSERTION_FORMS.iter().enumerate() {
        assert_initializer_matches_node(
            label,
            &format!("fx12d{index}"),
            &throwing_class(body),
            42.0,
        );
    }
    for (index, (label, body)) in ASSERTION_CALL_STATEMENT_FORMS.iter().enumerate() {
        assert_initializer_matches_node(
            label,
            &format!("fx12f{index}"),
            &throwing_class(body),
            42.0,
        );
    }
    for (index, (label, body)) in OPERAND_ASSERTION_CALLS.iter().enumerate() {
        assert_initializer_matches_node(
            label,
            &format!("fx12g{index}"),
            &annotated_throwing_class(body),
            42.0,
        );
    }
}

#[test]
fn a_source_the_emitter_cannot_represent_is_refused_in_both_wrapper_shapes() {
    for (label, return_type, tail, expected) in NON_NULLISH_UNION_REFUSALS {
        assert_node_value_and_refusal(
            &format!("{label}_ternary"),
            &optional_wrapper(return_type, "g() > 0", tail),
            5.0,
            expected,
        );
        assert_node_value_and_refusal(
            &format!("{label}_single"),
            &single_closure_wrapper(return_type, tail),
            5.0,
            expected,
        );
    }
}

#[test]
fn a_call_of_a_value_that_is_not_callable_is_refused() {
    for (label, body, message) in NOT_CALLABLE_UNANNOTATED_FORMS {
        assert_node_value_and_refusal(
            &format!("{label}_unannotated"),
            &throwing_class(body),
            42.0,
            message,
        );
    }
    for (label, body, message) in NOT_CALLABLE_ANNOTATED_FORMS {
        assert_node_value_and_refusal(
            &format!("{label}_annotated"),
            &annotated_throwing_class(body),
            42.0,
            message,
        );
    }
    for (label, body) in NOT_CALLABLE_UNION_CALLS {
        assert_node_value_and_refusal(label, &plain_class(body, true), 5.0, NOT_CALLABLE);
    }
}

#[test]
fn a_call_of_a_value_that_is_not_callable_is_refused_for_every_callee_shape() {
    for (label, body, expected, message) in NOT_CALLABLE_CALLEE_FORMS {
        assert_node_value_and_refusal(label, &function_body(body), *expected, message);
    }
    assert_node_value_and_refusal(
        "module_level_arrow",
        MODULE_LEVEL_NOT_CALLABLE_CALLEE,
        5.0,
        NOT_CALLABLE,
    );
    assert_node_value_and_refusal(
        "module_level_global_number",
        MODULE_LEVEL_NOT_CALLABLE_GLOBAL,
        42.0,
        NOT_CALLABLE,
    );
}

#[test]
fn a_mismatched_nullish_kind_is_reported_as_a_wrong_value_not_as_an_unbuildable_crate() {
    let source = undefined_wrapper(MIXED_NULLISH_KIND_TAIL);
    let printed = node_number("mixed_nullish_kind", &source, "got()");
    assert_eq!(
        printed, 2.0,
        "node must print 2 for `z === null ? 1 : 2` when the stored value is not `null`"
    );
    let out = compile(&source);
    let diagnostic = e0416(&out, "mixed_nullish_kind");
    assert!(
        diagnostic.message.contains(NULLISH_STORE),
        "the refusal must still explain that the declared type cannot hold `undefined`; got: {}",
        diagnostic.message
    );
    assert!(
        diagnostic
            .message
            .contains("would compute a different result"),
        "a stored `undefined` is represented as `null`, so the crate computes a different result; \
         got: {}",
        diagnostic.message
    );
    assert!(
        !diagnostic.message.contains("would not compile"),
        "the crate builds and computes a different value, so the message must not claim it would \
         not compile; got: {}",
        diagnostic.message
    );
    assert!(
        out.rust_source.is_none(),
        "a refused source must not emit rust; got:\n{}",
        out.rust_source.unwrap_or_default()
    );
    let same_result = compile(&optional_wrapper(
        "number | undefined",
        "g() > 0",
        MIXED_NULLISH_KIND_TAIL,
    ));
    let diagnostic = e0416(&same_result, "same_result_nullish_store");
    assert!(
        diagnostic.message.contains(WRONG_VALUE_NOT_UNBUILDABLE),
        "the return-5 control cannot represent the nullish kind correctly; got: {}",
        diagnostic.message
    );
    assert!(
        diagnostic.message.contains("would compute the same result"),
        "the return-5 control never produces a nullish value, so the result stays the same; got: {}",
        diagnostic.message
    );
    assert!(
        !diagnostic.message.contains("would not compile"),
        "the return-5 control builds and computes the same value, so the message must not claim it \
         would not compile; got: {}",
        diagnostic.message
    );
    assert!(
        same_result.rust_source.is_none(),
        "a refused source must not emit rust; got:\n{}",
        same_result.rust_source.unwrap_or_default()
    );
    let unbuildable = compile(&optional_wrapper(
        "number | undefined",
        "g() > 0",
        UNBUILDABLE_NULLISH_TAIL,
    ));
    let diagnostic = e0416(&unbuildable, "unbuildable_nullish_store");
    assert!(
        diagnostic.message.contains("would not compile"),
        "a genuinely unbuildable store must keep the would-not-compile message; got: {}",
        diagnostic.message
    );
    assert!(
        unbuildable.rust_source.is_none(),
        "a refused source must not emit rust; got:\n{}",
        unbuildable.rust_source.unwrap_or_default()
    );
}

#[test]
fn the_not_callable_diagnostic_is_anchored_at_the_call_it_names() {
    const SOURCE: &str = "export function got(): number { const mk = (): number => { const g = 5; \
         return g(); }; return mk(); }";
    let out = compile(SOURCE);
    let diagnostic = e0416(&out, "nested_closure_call");
    assert!(
        diagnostic
            .message
            .contains("this call site calls a value that is not a function"),
        "the message must describe the call the span points at, not an enclosing function body; \
         got: {}",
        diagnostic.message
    );
    let site = &SOURCE[diagnostic.span.start as usize..diagnostic.span.end as usize];
    assert_eq!(
        site, "g()",
        "the E0416 must point at the offending call inside the nested closure; got {site:?}"
    );
}

#[test]
fn the_recorded_debt_refusals_stay_refused() {
    assert_node_value_and_refusal("debt_void_return", DEBT_VOID_RETURN, 5.0, VOID_VALUE_USE);
    assert_node_value_and_refusal(
        "debt_constructed_call",
        DEBT_CONSTRUCTED_CALL,
        1.0,
        CONSTRUCTS_CALL_RESULT,
    );
}

#[test]
fn the_literal_snippets_keep_their_pre_existing_diagnostics() {
    for (label, source, code) in LITERAL_SNIPPETS {
        let out = compile(source);
        assert!(
            out.diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code.as_str() == *code),
            "{label}: expected a {code} diagnostic; got {:?}",
            out.diagnostics
        );
        assert!(
            out.rust_source.is_none(),
            "{label}: a refused source must not emit rust; got:\n{}",
            out.rust_source.unwrap_or_default()
        );
    }
}

#[test]
fn an_optional_index_over_a_non_nullable_function_array_is_accepted() {
    const SOURCE: &str = "function f(): number { return 5; }\n\
         export function got(): number { const a: (() => number)[] = [f]; return a?.[0](); }\n";
    assert_initializer_matches_node(
        "non_nullable_function_array_optional_index",
        "fx12j0",
        SOURCE,
        5.0,
    );
}

#[test]
fn an_optional_index_over_a_nullable_function_array_stays_refused() {
    const SOURCE: &str = "function f(): number { return 5; }\n\
         export function got(): number { const a: ((() => number)[] | null) = [f]; return a?.[0](); }\n";
    assert_node_value_and_refusal(
        "nullable_function_array_optional_index",
        SOURCE,
        5.0,
        OPTIONAL_INDEXED_CALLEE,
    );
}

#[test]
fn a_string_key_call_is_refused_with_a_string_key_message() {
    const MODULE_LEVEL: &str = "const o = { a: 1 };\n\
         const r = ((): number => { try { return o[\"a\"](); } catch { return 42; } })();\n\
         export function got(): number { return r; }\n";
    for (label, body, expected) in [
        (
            "array_push",
            "const arr: number[] = [1]; arr[\"push\"](3); return arr[0];",
            1.0,
        ),
        (
            "object_literal",
            "const o = { a: 1 }; return o[\"b\"]();",
            42.0,
        ),
        ("number", "const n = 5; n[\"push\"](); return 1;", 42.0),
    ] {
        assert_node_value_and_refusal(label, &function_body(body), expected, STRING_KEYED_CALLEE);
    }
    assert_node_value_and_refusal(
        "module_level_string_key",
        MODULE_LEVEL,
        42.0,
        STRING_KEYED_CALLEE,
    );
    assert_node_value_and_refusal(
        "template_key",
        &function_body("const o = { m: (): number => 5 }; return o[`m`]();"),
        5.0,
        STRING_KEYED_CALLEE,
    );
}

#[test]
fn an_internal_global_name_is_refused_only_while_it_is_undeclared() {
    const DECLARED: &str = "function __g(): number { return 1; }\n\
         export function got(): number { return __g(); }\n";
    const DECLARED_AFTER: &str = "export function got(): number { return __g(); }\n\
         function __g(): number { return 1; }\n";
    for (label, body, expected) in [
        ("undeclared", "return __g();", 42.0),
        ("undeclared_proto", "return __proto__();", 42.0),
    ] {
        assert_node_value_and_refusal(
            &format!("internal_global_{label}"),
            &function_body(body),
            expected,
            UNRESOLVED_GLOBAL,
        );
    }
    assert_initializer_matches_node("declared_internal_global", "fx12j1", DECLARED, 1.0);
    assert_initializer_matches_node("hoisted_internal_global", "fx12j2", DECLARED_AFTER, 1.0);
}

#[test]
fn a_call_through_an_unknown_callee_is_refused() {
    const NESTED: &str = "function f(): number { return 5; }\n\
         export function got(): number { const mk = (): number => { const g = f; return g(); }; \
         return mk(); }\n";
    for (label, body, expected, message) in [
        (
            "function_declaration_alias",
            "const g = f; return g();",
            5.0,
            UNTYPED_CALLEE,
        ),
        (
            "indexed_number",
            "const n = 5; const i = 0; return n[i]();",
            42.0,
            NOT_CALLABLE,
        ),
        (
            "constructed_number",
            "const g = 5; return new g();",
            42.0,
            NOT_A_CONSTRUCTOR,
        ),
    ] {
        assert_node_value_and_refusal(label, &function_body(body), expected, message);
    }
    let out = compile(NESTED);
    let diagnostic = out
        .diagnostics
        .iter()
        .find(|diagnostic| {
            diagnostic.code.as_str() == "E0416" && diagnostic.message.contains(UNTYPED_CALLEE)
        })
        .unwrap_or_else(|| {
            panic!(
                "a call through a local that only aliases a function declaration must be refused \
                 with {UNTYPED_CALLEE:?}; got {:?}",
                out.diagnostics
            )
        });
    let site = &NESTED[diagnostic.span.start as usize..diagnostic.span.end as usize];
    assert_eq!(
        site, "g()",
        "the {UNTYPED_CALLEE:?} refusal must point at the untyped call `g()` inside the nested \
         closure, not at `mk()`; got {site:?}"
    );
    assert!(
        out.rust_source.is_none(),
        "a refused source must not emit rust; got:\n{}",
        out.rust_source.unwrap_or_default()
    );
}

#[test]
fn the_mixed_nullish_kind_text_names_the_kind_the_local_cannot_hold() {
    let source = optional_wrapper(
        "number | null",
        "g() > 0",
        "const z: number | undefined = f(); return 5;",
    );
    let out = compile(&source);
    let diagnostic = e0416(&out, "null_source_undefined_target");
    assert!(
        diagnostic.message.contains("may be `null`"),
        "the source stores `null`, so the message must name `null`; got: {}",
        diagnostic.message
    );
    assert!(
        diagnostic.message.contains("cannot hold `null`"),
        "the declared `number | undefined` local cannot hold `null`; got: {}",
        diagnostic.message
    );
    assert!(
        !diagnostic.message.contains("`undefined`"),
        "the value is never `undefined` here, so the message must not name `undefined`; got: {}",
        diagnostic.message
    );
}

#[test]
fn the_mixed_nullish_kind_text_distinguishes_a_reachable_undefined() {
    let never_undefined = optional_wrapper(
        "number | undefined",
        "g() > 0",
        "const z: number | null = f(); return z === null ? 1 : 2;",
    );
    let defined = compile(&never_undefined);
    let diagnostic = e0416(&defined, "unreachable_undefined");
    assert!(
        !diagnostic
            .message
            .contains("would compute a different result"),
        "the closure never returns `undefined`, so the crate computes the same result; got: {}",
        diagnostic.message
    );
    assert!(
        diagnostic.message.contains("would compute the same result"),
        "the message must say the result is the same; got: {}",
        diagnostic.message
    );
    let always_undefined = undefined_wrapper(MIXED_NULLISH_KIND_TAIL);
    let undefined_value = compile(&always_undefined);
    let diagnostic = e0416(&undefined_value, "reachable_undefined");
    assert!(
        diagnostic
            .message
            .contains("would compute a different result"),
        "the closure does return `undefined`, so the crate computes a different result; got: {}",
        diagnostic.message
    );
    assert!(
        diagnostic
            .message
            .contains("a stored `undefined` would be represented as `null`"),
        "the message must explain how the stored value is misrepresented; got: {}",
        diagnostic.message
    );
}

#[test]
fn the_single_closure_refusal_does_not_claim_a_ternary() {
    let source = single_closure_wrapper("number | string", "const z: number = f(); return 5;");
    let out = compile(&source);
    let diagnostic = e0416(&out, "single_closure");
    assert!(
        !diagnostic.message.contains("ternary"),
        "a single closure initializer is not a ternary, so the message must not say it is; got: {}",
        diagnostic.message
    );
    assert!(
        diagnostic.message.contains("cannot be represented in Rust"),
        "the message must still explain why the crate would not compile; got: {}",
        diagnostic.message
    );
}

fn nullish_kind_wrapper(body: &str) -> String {
    format!(
        "function g(): number {{ return 5; }}\n\
         class A {{ x: number = ((): number => {{ const c = g() > 0; const f = c ? \
         ((): number | null => {{ {body} }}) : ((): number | null => {{ {body} }}); \
         const z: number | undefined = f(); return z === undefined ? 1 : 2; }})(); }}\n\
         export function got(): number {{ try {{ return new A().x; }} catch {{ return 42; }} }}\n"
    )
}

#[test]
fn the_nullish_kind_message_only_counts_a_value_the_body_can_return() {
    for (label, body) in [
        ("dead_undefined_store", "const dead = undefined; return 5;"),
        ("dead_null_store", "const dead = null; return 5;"),
        (
            "dead_closure_returning_null",
            "const dead = (): null => null; return 5;",
        ),
        (
            "dead_iife_returning_undefined",
            "((): undefined => undefined)(); return 5;",
        ),
        (
            "dead_ternary_store",
            "const dead = g() ? undefined : 1; return 5;",
        ),
    ] {
        let out = compile(&nullish_kind_wrapper(body));
        let diagnostic = e0416(&out, label);
        assert!(
            diagnostic.message.contains("would compute the same result"),
            "{label}: the closure body never returns a nullish value, so the message must say the \
             result is the same; got: {}",
            diagnostic.message
        );
        assert!(
            !diagnostic
                .message
                .contains("would compute a different result"),
            "{label}: the closure body never returns a nullish value, so the message must not claim \
             a different result; got: {}",
            diagnostic.message
        );
    }
    for (label, body) in [
        ("returned_null", "return null;"),
        (
            "returned_null_in_a_branch",
            "if (g() > 0) { return null; } return 5;",
        ),
        ("returned_null_in_a_ternary", "return g() > 0 ? null : 5;"),
    ] {
        let out = compile(&nullish_kind_wrapper(body));
        let diagnostic = e0416(&out, label);
        assert!(
            diagnostic
                .message
                .contains("would compute a different result"),
            "{label}: the closure body does return `null`, so the message must claim a different \
             result; got: {}",
            diagnostic.message
        );
    }
}

#[test]
fn the_optional_index_call_shapes_the_emitter_cannot_represent_are_refused() {
    const NULLABLE_ARRAY: &str = "function f(): number { return 5; }\n\
         export function got(): number { const a: ((() => number)[] | null) = [f]; return SHAPE; }\n";
    const NULLABLE_ELEMENTS: &str = "function f(): number { return 5; }\n\
         export function got(): number { const a: ((() => number) | null)[] = [f]; return SHAPE; }\n";
    for (label, template, shape, expected) in [
        (
            "nullable_array_optional_call",
            NULLABLE_ARRAY,
            "a?.[0]?.()",
            5.0,
        ),
        (
            "nullable_elements_optional_call",
            NULLABLE_ELEMENTS,
            "a?.[0]?.()",
            5.0,
        ),
        (
            "nullable_array_asserted_call",
            NULLABLE_ARRAY,
            "(a?.[0] as () => number)()",
            5.0,
        ),
        (
            "nullable_array_non_null_call",
            NULLABLE_ARRAY,
            "a?.[0]!()",
            5.0,
        ),
        (
            "nullable_array_optional_index",
            NULLABLE_ARRAY,
            "a?.[0]()",
            5.0,
        ),
    ] {
        assert_node_value_and_refusal(
            label,
            &template.replace("SHAPE", shape),
            expected,
            OPTIONAL_INDEXED_CALLEE,
        );
    }
    for (label, template, shape, expected) in [
        (
            "nullable_array_asserted_index",
            NULLABLE_ARRAY,
            "a![0]()",
            5.0,
        ),
        (
            "nullable_array_double_asserted_index",
            NULLABLE_ARRAY,
            "a![0]!()",
            5.0,
        ),
        ("nullable_array_plain_index", NULLABLE_ARRAY, "a[0]()", 5.0),
    ] {
        assert_node_value_and_refusal(
            label,
            &template.replace("SHAPE", shape),
            expected,
            INDEXED_NULLISH_CALLEE,
        );
    }
}

const OPTIONAL_INDEX_ACCEPTED_FORMS: &[(&str, &str, f64)] = &[
    (
        "plain_array_optional_call",
        "const a: (() => number)[] = [f]; return a?.[0]?.();",
        5.0,
    ),
    (
        "plain_array_asserted_optional_call",
        "const a: (() => number)[] = [f]; return (a?.[0] as () => number)?.();",
        5.0,
    ),
    (
        "plain_array_optional_call_statement",
        "let hits = 0; const h = (): number => { hits = hits + 1; return 5; }; \
         const a: (() => number)[] = [h]; a?.[0]?.(); return hits;",
        1.0,
    ),
    (
        "plain_array_optional_index_only_statement",
        "let hits = 0; const h = (): number => { hits = hits + 1; return 5; }; \
         const a: (() => number)[] = [h]; a[0]?.(); return hits;",
        1.0,
    ),
    (
        "nullable_element_asserted_optional_call",
        "const a: ((() => number) | null)[] = [f]; return (a?.[0] as () => number)?.();",
        5.0,
    ),
    (
        "nullable_element_optional_call_statement",
        "let hits = 0; const h = (): number => { hits = hits + 1; return 5; }; \
         const a: ((() => number) | null)[] = [h]; a?.[0]?.(); return hits;",
        1.0,
    ),
];

#[test]
fn an_optional_index_call_the_emitter_can_represent_builds_and_prints_node_value() {
    for (index, (label, body, expected)) in OPTIONAL_INDEX_ACCEPTED_FORMS.iter().enumerate() {
        assert_initializer_matches_node(
            label,
            &format!("fx12n{index}"),
            &function_body(body),
            *expected,
        );
    }
}

const OPTIONAL_INDEX_REFUSED_FORMS: &[(&str, &str, f64)] = &[
    (
        "nullable_array_optional_call",
        "const a: ((() => number)[] | null) = [f]; return a?.[0]?.();",
        5.0,
    ),
    (
        "nullable_array_asserted_optional_call",
        "const a: ((() => number)[] | null) = [f]; return (a?.[0] as () => number)?.();",
        5.0,
    ),
    (
        "nullable_array_optional_call_statement",
        "const a: ((() => number)[] | null) = [f]; a?.[0]?.(); return 5;",
        5.0,
    ),
    (
        "nullable_element_optional_call_value_used",
        "const a: ((() => number) | null)[] = [f]; return a?.[0]?.();",
        5.0,
    ),
    (
        "empty_array_optional_call",
        "const a: (() => number)[] = []; const r: number | undefined = a?.[0]?.(); \
         return r === undefined ? 7 : 1;",
        7.0,
    ),
    (
        "out_of_bounds_optional_call",
        "const a: (() => number)[] = [f]; const r: number | undefined = a?.[5]?.(); \
         return r === undefined ? 7 : 1;",
        7.0,
    ),
];

#[test]
fn an_optional_index_call_the_emitter_cannot_represent_stays_refused() {
    for (label, body, expected) in OPTIONAL_INDEX_REFUSED_FORMS {
        assert_node_value_and_refusal(
            label,
            &function_body(body),
            *expected,
            OPTIONAL_INDEXED_CALLEE,
        );
    }
}

const OPTIONAL_INDEX_CONTEXTS: &[(&str, &str, f64)] = &[
    (
        "default_parameter",
        "function f(): number { return 5; }\n\
         function h(x: number = ((): number => { const a: (() => number)[] = [f]; \
         return a?.[0]?.(); })()): number { return x; }\n\
         export function got(): number { return h(); }\n",
        5.0,
    ),
    (
        "default_parameter_asserted",
        "function f(): number { return 5; }\n\
         function h(x: number = ((): number => { const a: (() => number)[] = [f]; \
         return (a?.[0] as () => number)?.(); })()): number { return x; }\n\
         export function got(): number { return h(); }\n",
        5.0,
    ),
    (
        "closure_return",
        "function f(): number { return 5; }\n\
         export function got(): number { const a: (() => number)[] = [f]; \
         const c = (): number => a?.[0]?.(); return c(); }\n",
        5.0,
    ),
    (
        "switch_arm",
        "function f(): number { return 5; }\n\
         export function got(): number { const a: (() => number)[] = [f]; \
         switch (1) { case 1: return a?.[0]?.(); } return 0; }\n",
        5.0,
    ),
    (
        "switch_arm_statement",
        "let hits: number = 0;\n\
         function f(): number { hits = hits + 1; return 5; }\n\
         export function got(): number { const a: (() => number)[] = [f]; \
         switch (1) { case 1: a?.[0]?.(); return hits; } return 0; }\n",
        1.0,
    ),
    (
        "try_catch",
        "function f(): number { return 5; }\n\
         export function got(): number { const a: (() => number)[] = [f]; \
         try { return a?.[0]?.(); } catch { return 42; } }\n",
        5.0,
    ),
    (
        "try_catch_statement",
        "let hits: number = 0;\n\
         function f(): number { hits = hits + 1; return 5; }\n\
         export function got(): number { const a: (() => number)[] = [f]; \
         try { a?.[0]?.(); } catch { return 42; } return hits; }\n",
        1.0,
    ),
    (
        "static_method",
        "function f(): number { return 5; }\n\
         class A { static m(): number { const a: (() => number)[] = [f]; return a?.[0]?.(); } }\n\
         export function got(): number { return A.m(); }\n",
        5.0,
    ),
    (
        "getter",
        "function f(): number { return 5; }\n\
         class A { get x(): number { const a: (() => number)[] = [f]; return a?.[0]?.(); } }\n\
         export function got(): number { return new A().x; }\n",
        5.0,
    ),
    (
        "class_method",
        "function f(): number { return 5; }\n\
         class A { m(): number { const a: (() => number)[] = [f]; return a?.[0]?.(); } }\n\
         export function got(): number { return new A().m(); }\n",
        5.0,
    ),
    (
        "class_method_asserted",
        "function f(): number { return 5; }\n\
         class A { m(): number { const a: ((() => number) | null)[] = [f]; \
         return (a?.[0] as () => number)?.(); } }\n\
         export function got(): number { return new A().m(); }\n",
        5.0,
    ),
    (
        "class_method_statement",
        "let hits: number = 0;\n\
         function f(): number { hits = hits + 1; return 5; }\n\
         class A { m(): number { const a: ((() => number) | null)[] = [f]; \
         a?.[0]?.(); return hits; } }\n\
         export function got(): number { return new A().m(); }\n",
        1.0,
    ),
    (
        "nested_closure",
        "function f(): number { return 5; }\n\
         export function got(): number { const a: (() => number)[] = [f]; \
         const c = (): number => { const d = (): number => a?.[0]?.(); return d(); }; \
         return c(); }\n",
        5.0,
    ),
    (
        "coalesce_assign",
        "function f(): number { return 5; }\n\
         export function got(): number { const a: (() => number)[] = [f]; \
         let r: number | undefined; r ??= a?.[0]?.(); return r === undefined ? 7 : 1; }\n",
        1.0,
    ),
    (
        "coalesce_assign_asserted",
        "function f(): number { return 5; }\n\
         export function got(): number { const a: ((() => number) | null)[] = [f]; \
         let r: number | undefined; r ??= (a?.[0] as () => number)?.(); \
         return r === undefined ? 7 : 1; }\n",
        1.0,
    ),
];

#[test]
fn an_optional_index_call_builds_in_every_surrounding_position() {
    for (index, (label, source, expected)) in OPTIONAL_INDEX_CONTEXTS.iter().enumerate() {
        assert_initializer_matches_node(label, &format!("fx12o{index}"), source, *expected);
    }
}

#[test]
fn a_non_null_asserted_index_call_does_not_claim_an_optional_index() {
    for (label, body) in [
        (
            "non_null_asserted_index",
            "const a: ((() => number)[] | null) = [f]; return a![0]();",
        ),
        (
            "non_null_asserted_index_and_call",
            "const a: ((() => number)[] | null) = [f]; return a![0]!();",
        ),
        (
            "plain_index_of_a_nullable_array",
            "const a: ((() => number)[] | null) = [f]; return a[0]();",
        ),
    ] {
        let out = compile(&function_body(body));
        let diagnostic = e0416(&out, label);
        assert!(
            diagnostic.message.contains(INDEXED_NULLISH_CALLEE),
            "{label}: the source has no `?.`, so the message must describe an index of a value \
             that may be nullish; got: {}",
            diagnostic.message
        );
        assert!(
            !diagnostic.message.contains(OPTIONAL_INDEXED_CALLEE),
            "{label}: the source has no `?.`, so the message must not claim an optional index; \
             got: {}",
            diagnostic.message
        );
        assert!(
            out.rust_source.is_none(),
            "{label}: a refused source must not emit rust; got:\n{}",
            out.rust_source.unwrap_or_default()
        );
    }
    let out = compile(&function_body(
        "const a: ((() => number)[] | null) = [f]; return a?.[0]();",
    ));
    let diagnostic = e0416(&out, "optional_index_of_a_nullable_array");
    assert!(
        diagnostic.message.contains(OPTIONAL_INDEXED_CALLEE),
        "a source that really writes `?.[` must keep the optional-index message; got: {}",
        diagnostic.message
    );
}

#[test]
fn an_optional_call_over_an_empty_function_array_is_refused_instead_of_returning_the_wrong_value() {
    const EMPTY: &str = "function f(): number { return 5; }\n\
         export function got(): number { const a: (() => number)[] = []; const r = a?.[0]?.(); \
         return r === undefined ? 7 : 1; }\n";
    const EMPTY_NULLABLE: &str = "function f(): number { return 5; }\n\
         export function got(): number { const a: ((() => number)[] | null) = []; \
         const r = a?.[0]?.(); return r === undefined ? 7 : 1; }\n";
    for (label, source) in [
        ("empty_function_array", EMPTY),
        ("empty_nullable_function_array", EMPTY_NULLABLE),
    ] {
        assert_node_value_and_refusal(label, source, 7.0, OPTIONAL_INDEXED_CALLEE);
    }
}

#[test]
fn a_nested_function_array_literal_builds_and_prints_node_value() {
    const SOURCE: &str = "function f(): number { return 5; }\n\
         export function got(): number { const a: (() => number)[][] = [[f]]; return a[0][0](); }\n";
    assert_initializer_matches_node("nested_function_array_literal", "fx12k0", SOURCE, 5.0);
}

#[test]
fn a_nested_number_array_literal_builds_and_prints_node_value() {
    const SOURCE: &str = "export function got(): number { const a: number[][] = [[1, 2], [3, 4]]; \
         return a[1][0]; }\n";
    assert_initializer_matches_node("nested_number_array_literal", "fx12k1", SOURCE, 3.0);
}

#[test]
fn a_constructor_call_of_a_plain_value_is_refused() {
    for (label, body, expected) in [
        (
            "new_number",
            "try { new (5)(); return 1; } catch { return 42; }",
            42.0,
        ),
        (
            "new_string",
            "try { new (\"x\")(); return 1; } catch { return 42; }",
            42.0,
        ),
        (
            "new_array",
            "try { new ([])(); return 1; } catch { return 42; }",
            42.0,
        ),
        (
            "new_object",
            "try { new ({})(); return 1; } catch { return 42; }",
            42.0,
        ),
        (
            "new_indexed_number",
            "const a: number[] = [5]; try { new (a[0])(); return 1; } catch { return 42; }",
            42.0,
        ),
        (
            "new_local_number",
            "const g = 5; try { new g(); return 1; } catch { return 42; }",
            42.0,
        ),
    ] {
        assert_node_value_and_refusal(
            label,
            &format!("export function got(): number {{ {body} }}\n"),
            expected,
            NOT_A_CONSTRUCTOR,
        );
    }
}

#[test]
fn a_call_of_a_literal_callee_is_refused() {
    for (label, body, expected) in [
        (
            "undefined_callee",
            "try { undefined(); return 1; } catch { return 42; }",
            42.0,
        ),
        (
            "null_callee",
            "try { null(); return 1; } catch { return 42; }",
            42.0,
        ),
    ] {
        assert_node_value_and_refusal(
            label,
            &format!("export function got(): number {{ {body} }}\n"),
            expected,
            NOT_CALLABLE,
        );
    }
}

#[test]
fn a_call_of_a_binding_the_frontend_cannot_treat_as_a_function_is_refused() {
    const PARAMETER: &str = "function h(g: number): number { return g(); }\n\
         export function got(): number { try { return h(5); } catch { return 42; } }\n";
    const DESTRUCTURED: &str = "export function got(): number { const {x} = {x: 5}; \
         try { return x(); } catch { return 42; } }\n";
    const FOR_OF: &str = "export function got(): number { try { for (const x of [1, 2]) x(); \
         return 1; } catch { return 42; } }\n";
    assert_node_value_and_refusal("parameter_number", PARAMETER, 42.0, NOT_CALLABLE);
    assert_node_value_and_refusal("destructured_number", DESTRUCTURED, 42.0, UNTYPED_CALLEE);
    assert_node_value_and_refusal("for_of_number", FOR_OF, 42.0, NOT_CALLABLE);
}

#[test]
fn the_not_callable_text_is_not_used_for_values_that_are_really_functions() {
    const ALIASED: &str = "function f(): number { return 5; }\n\
         export function got(): number { const g = f; return g(); }\n";
    const STRING_KEY: &str = "function f(): number { return 5; }\n\
         export function got(): number { const o = { m: f }; return o[\"m\"](); }\n";
    const OPTIONAL_INDEX: &str = "function f(): number { return 5; }\n\
         export function got(): number { const a: ((() => number)[] | null) = [f]; return a?.[0](); }\n";
    for (label, source, message) in [
        ("aliased_function", ALIASED, UNTYPED_CALLEE),
        ("string_key_method", STRING_KEY, STRING_KEYED_CALLEE),
        (
            "nullable_array_call",
            OPTIONAL_INDEX,
            OPTIONAL_INDEXED_CALLEE,
        ),
    ] {
        let out = compile(source);
        let diagnostic = e0416(&out, label);
        assert!(
            diagnostic.message.contains(message),
            "{label}: the refusal must describe the real reason; got: {}",
            diagnostic.message
        );
        assert!(
            !diagnostic.message.contains(NOT_CALLABLE),
            "{label}: the callee really is a function, so the message must not claim otherwise; \
             got: {}",
            diagnostic.message
        );
    }
    let out = compile(
        "export function got(): number { try { const g = 5; new g(); return 1; } catch { return 42; } }\n",
    );
    let diagnostic = e0416(&out, "constructed_number");
    assert!(
        diagnostic.message.contains(NOT_A_CONSTRUCTOR),
        "a `new` on a number is not a call, so the message must describe a construction; got: {}",
        diagnostic.message
    );
    assert!(
        !diagnostic.message.contains(NOT_CALLABLE),
        "a `new` on a number is not a call, so the message must not say it calls a non-function; \
         got: {}",
        diagnostic.message
    );
}

fn assert_generated_crate_fails(label: &str, package: &str, source: &str, expected: &str) {
    let out = compile(source);
    assert!(
        !out.has_errors(),
        "{label}: the AOT frontend still accepts this shape, so the debt is recorded against the \
         backend; got {:?}",
        out.diagnostics
    );
    let rust = out.rust_source.expect("rust_source");
    let output = run_generated_crate_output(package, &rust, &generated_main(package));
    assert!(
        !output.status.success(),
        "{label}: the generated crate must still fail to build"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(expected),
        "{label}: rustc must still report {expected}; got:\n{stderr}"
    );
}

fn assert_frontend_refuses_with(label: &str, source: &str, code: &str) {
    let out = compile(source);
    assert!(
        out.diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code.as_str() == code),
        "{label}: expected a {code} diagnostic; got {:?}",
        out.diagnostics
    );
    assert!(
        out.rust_source.is_none(),
        "{label}: a refused source must not emit rust; got:\n{}",
        out.rust_source.unwrap_or_default()
    );
}

const DEBT_NEW_ERROR: &str =
    "export function got(): number { try { new Error(); return 1; } catch { return 42; } }\n";
const DEBT_PARSE_INT: &str = "export function got(): number { return parseInt(\"5\"); }\n";
const DEBT_NUMBER: &str = "export function got(): number { return Number(\"5\"); }\n";
const DEBT_OPTIONAL_CALL_VALUE: &str = "function f(): number { return 5; }\n\
     export function got(): number { const g: (() => number) | null = f; return g?.(); }\n";
const DEBT_ARRAY_MAP: &str = "function g(x: number): number { return x; }\n\
     export function got(): number { const a: number[] = [1]; const b = a.map(g); return b[0]; }\n";
const DEBT_NAMESPACE_METHOD: &str = "namespace h { export function run(): number { return 5; } }\n\
     export function got(): number { return h.run(); }\n";
const DEBT_NEW_TERNARY: &str = "class C { x: number = 1; }\nclass D { x: number = 2; }\n\
     export function got(): number { const cond = true; return new (cond ? C : D)().x; }\n";
const DEBT_NEW_NAMESPACE: &str = "namespace ns { export class C { x: number = 1; } }\n\
     export function got(): number { return new ns.C().x; }\n";
const DEBT_OPTIONAL_METHOD_VALUE: &str = "class C { m(): number { return 5; } }\n\
     export function got(): number { const c: C | null = new C(); const r = c?.m(); \
     return r === undefined ? 7 : r; }\n";
const DEBT_NAMESPACE_METHOD_LOWERED: &str = "var h;\n\
     (function (h) { function run() { return 5; } h.run = run; })(h || (h = {}));\n\
     function got() { return h.run(); }\n";
const DEBT_NEW_NAMESPACE_LOWERED: &str = "var ns;\n\
     (function (ns) { class C { constructor() { this.x = 1; } } ns.C = C; })(ns || (ns = {}));\n\
     function got() { return new ns.C().x; }\n";

#[test]
fn the_pre_existing_callee_debt_keeps_its_exact_diagnostics() {
    for (label, package, source, expected) in [
        ("new_error", "fx12l0", DEBT_NEW_ERROR, "E0422"),
        ("parse_int", "fx12l1", DEBT_PARSE_INT, "E0425"),
        ("number_global", "fx12l2", DEBT_NUMBER, "E0425"),
        (
            "optional_call_value",
            "fx12l3",
            DEBT_OPTIONAL_CALL_VALUE,
            "E0308",
        ),
    ] {
        assert_generated_crate_fails(label, package, source, expected);
    }
    for (label, source, code) in [
        ("array_map", DEBT_ARRAY_MAP, "E0414"),
        ("new_ternary", DEBT_NEW_TERNARY, "E0414"),
        ("optional_method_value", DEBT_OPTIONAL_METHOD_VALUE, "P0018"),
    ] {
        assert_frontend_refuses_with(label, source, code);
    }
}

#[test]
fn the_retired_namespace_debt_matches_the_lowered_javascript() {
    for (label, package, source, lowered, expected) in [
        (
            "namespace_method",
            "fx12n0",
            DEBT_NAMESPACE_METHOD,
            DEBT_NAMESPACE_METHOD_LOWERED,
            5.0,
        ),
        (
            "new_namespace",
            "fx12n1",
            DEBT_NEW_NAMESPACE,
            DEBT_NEW_NAMESPACE_LOWERED,
            1.0,
        ),
    ] {
        assert_eq!(
            node_number(label, lowered, "got()"),
            expected,
            "{label}: the JavaScript TypeScript lowers the namespace to must print {expected}"
        );
        let out = compile(source);
        assert!(
            !out.has_errors(),
            "{label}: the retired namespace debt must now compile; got {:?}",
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
        assert!(
            stdout.contains(&format!("value={expected}")),
            "{label}: the generated crate must print {expected}; got stdout:\n{stdout}"
        );
    }
}

#[test]
fn an_optional_call_in_statement_position_still_builds() {
    const OPTIONAL_CALL: &str = "let hits: number = 0;\n\
         function f(): number { hits = hits + 1; return 5; }\n\
         export function got(): number { const g: (() => number) | null = f; g?.(); return hits; }\n";
    const OPTIONAL_METHOD: &str = "let hits: number = 0;\n\
         class C { m(): number { hits = hits + 1; return 5; } }\n\
         export function got(): number { const c: C | null = new C(); c?.m(); return hits; }\n";
    assert_initializer_matches_node("optional_call_statement", "fx12m0", OPTIONAL_CALL, 1.0);
    assert_initializer_matches_node("optional_method_statement", "fx12m1", OPTIONAL_METHOD, 1.0);
}

#[test]
fn the_nullish_kind_message_counts_a_value_reached_through_a_local() {
    for (label, body) in [
        ("object_field", "const o = {v: null}; return o.v;"),
        (
            "annotated_object_field",
            "const o: {v: number | null} = {v: null}; return o.v;",
        ),
        ("array_element", "const arr = [null, 5]; return arr[0];"),
        (
            "mapped_array_element",
            "const arr = [1, 2]; const r = arr.map((x: number): number | null => null); \
             return r[0];",
        ),
        (
            "named_mapper_array_element",
            "const arr = [1, 2]; const cb = (x: number): number | null => null; \
             const r = arr.map(cb); return r[0];",
        ),
        (
            "generator_for_of_binding",
            "function* gen(): number | null { yield null; yield 5; } \
             for (const v of gen()) { if (g() > 0) return v; } return 5;",
        ),
    ] {
        let out = compile(&nullish_kind_wrapper(body));
        let diagnostic = e0416(&out, label);
        assert!(
            diagnostic
                .message
                .contains("would compute a different result"),
            "{label}: the closure body does return a nullish value, so the message must claim a \
             different result; got: {}",
            diagnostic.message
        );
        assert!(
            !diagnostic.message.contains("would compute the same result"),
            "{label}: the closure body does return a nullish value, so the message must not claim \
             the same result; got: {}",
            diagnostic.message
        );
    }
    for (label, body) in [
        ("dead_object_field", "const dead = {v: null}; return 5;"),
        (
            "dead_mapped_array",
            "const arr = [1, 2]; const dead = arr.map((x: number): number | null => null); \
             return 5;",
        ),
        (
            "dead_generator_loop",
            "function* gen(): number | null { yield null; } \
             for (const v of gen()) { if (g() > 0) { return 5; } } return 5;",
        ),
        ("clean_object_field", "const o = {v: 5}; return o.v;"),
        ("clean_array_element", "const arr = [1, 5]; return arr[0];"),
        (
            "clean_mapped_array",
            "const arr = [1, 2]; const r = arr.map((x: number): number => x); return r[0];",
        ),
    ] {
        let out = compile(&nullish_kind_wrapper(body));
        let diagnostic = e0416(&out, label);
        assert!(
            diagnostic.message.contains("would compute the same result"),
            "{label}: the closure body never returns a nullish value, so the message must say the \
             result is the same; got: {}",
            diagnostic.message
        );
        assert!(
            !diagnostic
                .message
                .contains("would compute a different result"),
            "{label}: the closure body never returns a nullish value, so the message must not claim \
             a different result; got: {}",
            diagnostic.message
        );
    }
}

#[test]
fn a_nested_array_literal_whose_elements_do_not_fit_the_declared_element_type_is_refused() {
    for (label, body) in [
        (
            "nested_mixed",
            "const a: number[][] = [[1, \"x\"]]; return a[0][0];",
        ),
        (
            "nested_string",
            "const a: number[][] = [[\"x\"]]; return 1;",
        ),
        (
            "nested_scalar_among_arrays",
            "const a: number[][] = [[1], 2]; return 1;",
        ),
        (
            "deeply_nested_string",
            "const a: number[][][] = [[[\"x\"]]]; return 1;",
        ),
        ("flat_mixed", "const a: number[] = [1, \"x\"]; return a[0];"),
        (
            "nested_bad_boolean",
            "const a: boolean[][] = [[1]]; return 1;",
        ),
    ] {
        assert_refusal(
            label,
            &format!("export function got(): number {{ {body} }}\n"),
            ARRAY_ELEMENT_MISMATCH,
        );
    }
}

#[test]
fn a_nested_array_literal_whose_elements_fit_the_declared_element_type_still_builds() {
    for (index, (label, body, expected)) in [
        (
            "nested_numbers",
            "const a: number[][] = [[1, 2], [3, 4]]; return a[1][0];",
            3.0,
        ),
        (
            "nested_strings",
            "const a: string[][] = [[\"x\"]]; return 1;",
            1.0,
        ),
        (
            "nested_booleans",
            "const a: boolean[][] = [[true]]; return 1;",
            1.0,
        ),
        (
            "nested_union",
            "const a: (number | string)[][] = [[1, \"x\"]]; return 1;",
            1.0,
        ),
        (
            "local_element",
            "const n = 1; const a: number[] = [n]; return a[0];",
            1.0,
        ),
        (
            "nested_optional_element",
            "const a: (number | null)[][] = [[null, 5]]; return 1;",
            1.0,
        ),
    ]
    .iter()
    .enumerate()
    {
        assert_initializer_matches_node(
            label,
            &format!("fx12q{index}"),
            &format!("export function got(): number {{ {body} }}\n"),
            *expected,
        );
    }
}

#[test]
fn the_module_level_nested_array_literal_keeps_its_pre_existing_diagnostic() {
    assert_frontend_refuses_with(
        "module_level_nested_array_literal",
        "const a: number[][] = [[1, 2]];\nexport function got(): number { return 1; }\n",
        "E0300",
    );
}
