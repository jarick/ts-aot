use std::sync::atomic::{AtomicU64, Ordering};

use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};
use ts_aot_test_support::run_generated_crate_output;

static NODE_COUNTER: AtomicU64 = AtomicU64::new(0);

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

fn e0416_message(out: &DriverOutput) -> String {
    match out
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code.as_str() == "E0416")
    {
        Some(diagnostic) => diagnostic.message.clone(),
        None => panic!("expected an E0416 diagnostic; got {:?}", out.diagnostics),
    }
}

fn assert_refused(source: &str, message: &str) {
    let out = compile(source);
    let text = e0416_message(&out);
    assert!(
        text.contains(message),
        "the refusal must name the real blocker ({message:?}); got: {text}"
    );
    assert!(
        out.rust_source.is_none(),
        "a refused source must not emit rust; got:\n{}",
        out.rust_source.unwrap_or_default()
    );
}

fn node_output(label: &str, source: &str, expression: &str) -> std::process::Output {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_fx_esc21_{}_{}_{}",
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

fn generated_main(package: &str) -> String {
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\n\
         struct NoHost;\nimpl Host for NoHost {{}}\n\n\
         fn main() {{\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    \
         let value = {package}::got(&ctx);\n    println!(\"value={{value}}\");\n}}\n"
    )
}

fn assert_builds_and_prints_node_value(label: &str, package: &str, source: &str, expected: f64) {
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

const ARRAY_MISMATCH: &str = "declared element type";

const REFUSED_ARRAY_LITERALS: &[(&str, &str)] = &[
    (
        "ternary_let",
        "function g(): number { return 1; }\n\
         export function got(): number { const a: number[][] = g() > 0 ? [[1]] : [[1, \"x\"]]; \
         return 1; }\n",
    ),
    (
        "return_value",
        "function f(): number[][] { return [[1, \"x\"]]; }\n\
         export function got(): number { return f()[0][0]; }\n",
    ),
    (
        "parameter_default",
        "function h(a: number[][] = [[1, \"x\"]]): number { return 1; }\n\
         export function got(): number { return h(); }\n",
    ),
    (
        "call_argument",
        "function h(a: number[][]): number { return 1; }\n\
         export function got(): number { return h([[1, \"x\"]]); }\n",
    ),
    (
        "coalesce_branch",
        "function g(): number { return 1; }\n\
         export function got(): number { const z: number[][] | null = g() > 0 ? [[1]] : null; \
         const a: number[][] = z ?? [[1, \"x\"]]; return 1; }\n",
    ),
    (
        "coalesce_return",
        "function f(z: number[][] | null): number[][] { return z ?? [[1, \"x\"]]; }\n\
         export function got(): number { return 1; }\n",
    ),
    (
        "spread_element",
        "export function got(): number { const b: string[] = [\"x\"]; \
         const a: number[][] = [[...b]]; return 1; }\n",
    ),
    (
        "nullable_element_local",
        "function g(): number { return 1; }\n\
         export function got(): number { const n: number | null = g() > 0 ? null : 1; \
         const a: number[][] = [[n]]; return 1; }\n",
    ),
    (
        "constructor_of_another_class",
        "class B { }\nclass C { }\n\
         export function got(): number { const a: B[][] = [[new C()]]; return 1; }\n",
    ),
    (
        "tuple_of_arrays",
        "export function got(): number { const a: [number[]] = [[1, \"x\"]]; return 1; }\n",
    ),
    (
        "asserted_object_field",
        "export function got(): number { const o = {a: [[1, \"x\"]] as number[][]}; return 1; }\n",
    ),
    (
        "class_field",
        "class K { a: number[][] = [[1, \"x\"]]; }\n\
         export function got(): number { return new K().a[0][0]; }\n",
    ),
];

#[test]
fn an_array_literal_that_does_not_fit_its_declared_type_is_refused_in_every_position() {
    for (_label, source) in REFUSED_ARRAY_LITERALS {
        assert_refused(source, ARRAY_MISMATCH);
    }
}

const READONLY_SOURCE: &str = "function f(): number { return 5; }\n\
     export function got(): number { const a: readonly (() => number)[] = [f]; \
     return a?.[0]?.(); }\n";
const TUPLE_SOURCE: &str = "function f(): number { return 5; }\n\
     export function got(): number { const a: [() => number] = [f]; return a?.[0]?.(); }\n";
const OBJECT_FIELD_SOURCE: &str = "function f(): number { return 5; }\n\
     export function got(): number { const o = {m: [f]}; return o.m?.[0]?.(); }\n";
const READONLY_PARAMETER_SOURCE: &str = "function f(): number { return 5; }\n\
     function h(a: readonly (() => number)[]): number { return a?.[0]?.(); }\n\
     export function got(): number { return h([f]); }\n";
const REASSIGNED_LOCAL_SOURCE: &str = "function f(): number { return 5; }\n\
     export function got(): number { let a: (() => number)[] = []; a = [f]; \
     return a?.[0]?.(); }\n";

#[test]
fn an_optional_index_refusal_names_the_real_blocker_instead_of_nullishness() {
    let readonly = compile(READONLY_SOURCE);
    assert!(
        readonly
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code.as_str() == "E0414"),
        "a readonly array has no representable type, so the untyped-local diagnostic must fire; \
         got {:?}",
        readonly.diagnostics
    );
    assert!(
        readonly.diagnostics.iter().all(|diagnostic| !diagnostic
            .message
            .contains("calls through an optional index")),
        "the readonly array is not nullish, so no message may claim an optional nullish index; \
         got {:?}",
        readonly.diagnostics
    );
    let tuple = compile(TUPLE_SOURCE);
    assert!(
        tuple
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code.as_str() == "E0420"),
        "a tuple index is not an optional nullish index, so E0420 must fire; got {:?}",
        tuple.diagnostics
    );
    assert!(
        tuple.diagnostics.iter().all(|diagnostic| !diagnostic
            .message
            .contains("calls through an optional index")),
        "a tuple is not nullish; got {:?}",
        tuple.diagnostics
    );
    for (label, source) in [
        ("object_field", OBJECT_FIELD_SOURCE),
        ("readonly_parameter", READONLY_PARAMETER_SOURCE),
    ] {
        let out = compile(source);
        let message = e0416_message(&out);
        assert!(
            message.contains("whose type the AOT frontend cannot determine"),
            "{label}: the blocker is type inference, so the message must say so; got: {message}"
        );
        assert!(
            !message.contains("calls through an optional index"),
            "{label}: the value is not nullish, so the message must not claim an optional nullish \
             index; got: {message}"
        );
    }
    let reassigned = compile(REASSIGNED_LOCAL_SOURCE);
    assert!(
        reassigned.diagnostics.iter().all(|diagnostic| !diagnostic
            .message
            .contains("calls through an optional index")),
        "the local is reassigned to a non-empty array, so the index is in range; got {:?}",
        reassigned.diagnostics
    );
    assert_builds_and_prints_node_value("reassigned_local", "fx21a", REASSIGNED_LOCAL_SOURCE, 5.0);
}

const INLINE_FUNCTION_ARRAY_SOURCE: &str = "function f(): number { return 5; }\n\
     function h(a: (() => number)[]): number { return a?.[0]?.(); }\n\
     export function got(): number { return h([f]); }\n";
const ASSERTED_FUNCTION_ARRAY_SOURCE: &str = "function f(): number { return 5; }\n\
     export function got(): number { const a = [f] as (() => number)[]; return a?.[0]?.(); }\n";

#[test]
fn a_function_array_in_a_call_argument_or_an_assertion_builds_and_prints_the_node_value() {
    assert_builds_and_prints_node_value(
        "inline_call_argument",
        "fx21b",
        INLINE_FUNCTION_ARRAY_SOURCE,
        5.0,
    );
    assert_builds_and_prints_node_value(
        "asserted_local",
        "fx21c",
        ASSERTED_FUNCTION_ARRAY_SOURCE,
        5.0,
    );
}

fn nullish_wrapper(body: &str) -> String {
    format!(
        "function g(): number {{ return 5; }}\n\
         class A {{ x: number = ((): number => {{ const c = g() > 0; const f = c ? \
         ((): number | null => {{ {body} }}) : ((): number | null => {{ {body} }}); \
         const z: number | undefined = f(); return 5; }})(); }}\n\
         export function got(): number {{ try {{ return new A().x; }} catch {{ return 42; }} }}\n"
    )
}

#[test]
fn a_statically_false_branch_does_not_claim_a_different_result() {
    for (label, body) in [
        (
            "if_false",
            "if (false) { const o = {v: null}; return o.v; } return 5;",
        ),
        (
            "while_false",
            "while (false) { const o = {v: null}; return o.v; } return 5;",
        ),
    ] {
        let out = compile(&nullish_wrapper(body));
        let message = e0416_message(&out);
        assert!(
            message.contains("would compute the same result"),
            "{label}: the dead branch never returns `null`, so the crate computes the same result; \
             got: {message}"
        );
        assert!(
            !message.contains("would compute a different result"),
            "{label}: the dead branch never returns `null`; got: {message}"
        );
    }
}

#[test]
fn a_nullish_value_the_body_really_returns_claims_a_different_result() {
    for (label, body) in [
        (
            "thrown_then_caught",
            "try { throw null; } catch (e) { return e as number; }",
        ),
        (
            "map_get",
            "const m = new Map<string, number | null>(); m.set(\"k\", null); \
             const v = m.get(\"k\"); return v as number;",
        ),
        (
            "called_closure_ternary",
            "const mk = g() > 0 ? ((): number | null => null) : ((): number | null => 5); \
             return mk() as number;",
        ),
        (
            "destructured_field",
            "const o = {v: null}; const {v} = o; return v as number;",
        ),
    ] {
        let out = compile(&nullish_wrapper(body));
        let message = e0416_message(&out);
        assert!(
            message.contains("would compute a different result"),
            "{label}: the body really returns `null`, so the crate computes a different result; \
             got: {message}"
        );
        assert!(
            !message.contains("would compute the same result"),
            "{label}: the body really returns `null`; got: {message}"
        );
    }
}
