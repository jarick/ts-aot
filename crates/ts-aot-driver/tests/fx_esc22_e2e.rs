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
        "ts_aot_fx_esc22_{}_{}_{}",
        std::process::id(),
        label,
        counter
    ));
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

fn node_stdout(label: &str, source: &str, expression: &str) -> String {
    let output = node_output(label, source, expression);
    assert!(
        output.status.success(),
        "{label}: node --experimental-strip-types must run the fixture;\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn node_number(label: &str, source: &str, expression: &str) -> f64 {
    let printed = node_stdout(label, source, expression);
    printed.parse::<f64>().unwrap_or_else(|_| {
        panic!("{label}: node must print a number for `{expression}`, got {printed:?}")
    })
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
        "{label}: node returns {expected} here, but the AOT compiler refuses the source: {:?}",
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

fn nullish_kind_wrapper(body: &str) -> String {
    format!(
        "function g(): number {{ return 5; }}\n\
         class A {{ x: number = ((): number => {{ const c = g() > 0; const f = c ? \
         ((): number | null => {{ {body} }}) : ((): number | null => {{ {body} }}); \
         const z: number | undefined = f(); return 5; }})(); }}\n\
         export function got(): number {{ try {{ return new A().x; }} catch {{ return 42; }} }}\n"
    )
}

fn assert_same_result(label: &str, body: &str) {
    let source = nullish_kind_wrapper(body);
    assert_eq!(
        node_number(label, &source, "got()"),
        5.0,
        "{label}: node must return 5"
    );
    let out = compile(&source);
    let diagnostic = e0416(&out, label);
    assert!(
        diagnostic.message.contains("would compute the same result"),
        "{label}: the dead branch never returns a nullish value, so the message must say the \
         result is the same; got: {}",
        diagnostic.message
    );
    assert!(
        !diagnostic
            .message
            .contains("would compute a different result"),
        "{label}: the dead branch never returns a nullish value; got: {}",
        diagnostic.message
    );
}

fn assert_different_result(label: &str, body: &str) {
    let source = nullish_kind_wrapper(body);
    assert_eq!(
        node_number(label, &source, "got()"),
        5.0,
        "{label}: node must return 5"
    );
    let out = compile(&source);
    let diagnostic = e0416(&out, label);
    assert!(
        diagnostic
            .message
            .contains("would compute a different result"),
        "{label}: the reachable value really is nullish, so the message must claim a different \
         result; got: {}",
        diagnostic.message
    );
    assert!(
        !diagnostic.message.contains("would compute the same result"),
        "{label}: the reachable value really is nullish; got: {}",
        diagnostic.message
    );
}

#[test]
fn a_dead_statically_falsy_condition_does_not_claim_a_different_nullish_result() {
    for (label, body) in [
        (
            "if_empty_string",
            "if (\"\") { const o = {v: null}; return o.v; } return 5;",
        ),
        (
            "if_null",
            "if (null) { const o = {v: null}; return o.v; } return 5;",
        ),
        (
            "if_undefined",
            "if (undefined) { const o = {v: null}; return o.v; } return 5;",
        ),
        (
            "if_nan",
            "if (NaN) { const o = {v: null}; return o.v; } return 5;",
        ),
    ] {
        assert_same_result(label, body);
    }
}

#[test]
fn a_switch_without_a_matching_case_does_not_claim_a_different_nullish_result() {
    assert_same_result(
        "switch_without_a_matching_case",
        "switch (0) { case 1: { const o = {v: null}; return o.v; } } return 5;",
    );
}

#[test]
fn a_ternary_on_a_false_condition_does_not_claim_a_different_nullish_result() {
    assert_same_result("ternary_on_a_false_condition", "return false ? null : 5;");
}

#[test]
fn a_map_get_of_a_non_nullish_stored_value_does_not_claim_a_different_nullish_result() {
    assert_same_result(
        "map_get_of_a_non_nullish_stored_value",
        "const m = new Map<string, number | null>(); m.set(\"k\", 5); \
         const v = m.get(\"k\"); return v as number;",
    );
}

#[test]
fn the_statically_live_nullish_cases_still_claim_a_different_result() {
    for (label, body) in [
        (
            "if_false",
            "if (false) { const o = {v: null}; return o.v; } return 5;",
        ),
        (
            "while_false",
            "while (false) { const o = {v: null}; return o.v; } return 5;",
        ),
        (
            "if_zero",
            "if (0) { const o = {v: null}; return o.v; } return 5;",
        ),
        (
            "dead_branch_with_an_invoked_closure",
            "if (false) { const c = (): null => { return null; }; const d = c(); } return 5;",
        ),
    ] {
        assert_same_result(label, body);
    }
    assert_different_result(
        "do_while_false_body_runs_once",
        "do { const o = {v: null}; return o.v; } while (false);",
    );
    assert_different_result(
        "map_get_of_a_stored_null",
        "const m = new Map<string, number | null>(); m.set(\"k\", null); \
         const v = m.get(\"k\"); return v as number;",
    );
    assert_different_result(
        "switch_with_a_matching_case",
        "switch (0) { case 0: return null; } return 5;",
    );
    assert_different_result(
        "switch_on_a_dynamic_discriminant",
        "switch (g()) { case 1: return null; } return 5;",
    );
}

const NESTED_EMPTY_SOURCE: &str = "function f(): number { return 5; }\n\
     export function got(): number { const a = [[]] as (() => number)[][]; \
     const r = a?.[0]?.[0]?.(); return 5; }\n";

const EMPTY_ARGUMENT_SOURCE: &str = "function h(a: (() => number)[]): number { return a?.[0]?.(); }\n\
     export function got(): number { return h([]); }\n";

const NON_EMPTY_ARGUMENT_SOURCE: &str = "function f(): number { return 5; }\n\
     function h(a: (() => number)[]): number { return a?.[0]?.(); }\n\
     export function got(): number { return h([f]); }\n";

const OUT_OF_BOUNDS_REFUSAL: &str = "would panic";

#[test]
fn an_optional_index_call_over_a_nested_empty_array_is_refused() {
    assert_eq!(
        node_number("nested_empty_optional_index", NESTED_EMPTY_SOURCE, "got()"),
        5.0
    );
    let out = compile(NESTED_EMPTY_SOURCE);
    let diagnostic = e0416(&out, "nested_empty_optional_index");
    assert!(
        diagnostic.message.contains(OUT_OF_BOUNDS_REFUSAL),
        "the AOT crate would panic on the empty inner array, so the message must say so; got: {}",
        diagnostic.message
    );
    assert!(
        out.rust_source.is_none(),
        "a refused source must not emit rust; got:\n{}",
        out.rust_source.unwrap_or_default()
    );
}

#[test]
fn an_optional_index_call_over_an_empty_array_argument_is_refused() {
    assert_eq!(
        node_stdout(
            "empty_array_argument",
            EMPTY_ARGUMENT_SOURCE,
            "String(got())"
        ),
        "undefined"
    );
    let out = compile(EMPTY_ARGUMENT_SOURCE);
    let diagnostic = e0416(&out, "empty_array_argument");
    assert!(
        diagnostic.message.contains(OUT_OF_BOUNDS_REFUSAL),
        "the AOT crate would panic on the empty argument array, so the message must say so; got: \
         {}",
        diagnostic.message
    );
    assert!(
        out.rust_source.is_none(),
        "a refused source must not emit rust; got:\n{}",
        out.rust_source.unwrap_or_default()
    );
}

#[test]
fn the_same_optional_index_call_over_a_non_empty_array_argument_still_builds() {
    assert_initializer_matches_node(
        "non_empty_array_argument",
        "fx22a",
        NON_EMPTY_ARGUMENT_SOURCE,
        5.0,
    );
}
