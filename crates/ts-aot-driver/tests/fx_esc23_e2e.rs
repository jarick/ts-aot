use std::sync::atomic::{AtomicU64, Ordering};

use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};
use ts_aot_test_support::check_generated_crate;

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

fn node_stdout(label: &str, source: &str, expression: &str) -> String {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_fx_esc23_{}_{}_{}",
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
    assert!(
        output.status.success(),
        "{label}: node --experimental-strip-types must run the fixture;\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn node_got(label: &str, source: &str) -> String {
    node_stdout(label, source, "String(got())")
}

fn node_probe(label: &str, body: &str) -> String {
    let source = format!("export function probe(): string {{ {body} }}");
    node_stdout(label, &source, "probe()")
}

fn e0416_message(out: &DriverOutput, label: &str) -> String {
    match out
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code.as_str() == "E0416")
    {
        Some(diagnostic) => diagnostic.message.clone(),
        None => panic!(
            "{label}: expected an E0416 diagnostic; got {:?}",
            out.diagnostics
        ),
    }
}

fn with_call_helper(body: &str) -> String {
    format!(
        "function f(): number {{ return 5; }}\n\
         function h(a: (() => number)[]): number {{ return a?.[0]?.(); }}\n\
         {body}"
    )
}

const EMPTY_ARRAY_PROGRAMS: &[(&str, &str)] = &[
    (
        "nested_index_optional_call",
        "export function got(): number { const a = [] as (() => number)[][]; \
         a?.[0]?.[0]?.(); return 5; }",
    ),
    (
        "class_field_argument",
        "class C { arr: (() => number)[] = []; }\n\
         export function got(): number { const c = new C(); h(c.arr); return 5; }",
    ),
    (
        "call_returning_an_array_literal",
        "function g(): (() => number)[] { return []; }\n\
         export function got(): number { h(g()); return 5; }",
    ),
    (
        "coalesce_over_null",
        "export function got(): number { \
         const a = (null as (() => number)[] | null) ?? []; h(a); return 5; }",
    ),
    (
        "object_literal_field",
        "export function got(): number { const o = { a: [] as (() => number)[] }; \
         h(o.a); return 5; }",
    ),
    (
        "invoked_closure",
        "export function got(): number { h(((): (() => number)[] => [])()); return 5; }",
    ),
    (
        "coalesce_over_undefined",
        "export function got(): number { \
         const a = (undefined as (() => number)[] | undefined) ?? []; h(a); return 5; }",
    ),
];

#[test]
fn an_empty_array_argument_the_callee_indexes_is_refused_before_it_panics() {
    for (label, body) in EMPTY_ARRAY_PROGRAMS {
        let source = with_call_helper(body);
        assert_eq!(
            node_got(label, &source),
            "5",
            "{label}: node must run the fixture"
        );
        let out = compile(&source);
        let message = e0416_message(&out, label);
        assert!(
            message.contains("would panic"),
            "{label}: the generated crate would index an empty array, so the refusal must say so; \
             got: {message}"
        );
        assert!(
            out.rust_source.is_none(),
            "{label}: a refused source must not emit rust; got:\n{}",
            out.rust_source.unwrap_or_default()
        );
    }
}

const ACCEPTED_CALL_PROGRAMS: &[(&str, &str)] = &[
    (
        "literal_single_element",
        "function f(): number { return 5; }\n\
         function h(a: (() => number)[]): number { return a?.[0]?.(); }\n\
         export function got(): number { return h([f]); }",
    ),
    (
        "literal_second_index",
        "function f(): number { return 5; }\n\
         function h(a: (() => number)[]): number { return a?.[1]?.(); }\n\
         export function got(): number { return h([f, f]); }",
    ),
    (
        "spread_argument",
        "function f(): number { return 5; }\n\
         function h(a: (() => number)[]): number { return a?.[0]?.(); }\n\
         export function got(): number { const xs: (() => number)[] = [f]; return h([...xs]); }",
    ),
    (
        "variable_argument",
        "function f(): number { return 5; }\n\
         function h(a: (() => number)[]): number { return a?.[0]?.(); }\n\
         export function got(): number { const a: (() => number)[] = [f]; return h(a); }",
    ),
    (
        "default_parameter",
        "function f(): number { return 5; }\n\
         function k(a: (() => number)[] = [f]): number { return a?.[0]?.(); }\n\
         export function got(): number { return k(); }",
    ),
    (
        "unknown_length_parameter",
        "function f(): number { return 5; }\n\
         function k(a: (() => number)[]): number { return a?.[0]?.(); }\n\
         export function got(): number { return k([f]); }",
    ),
    (
        "non_empty_call_return",
        "function f(): number { return 5; }\n\
         function g(): (() => number)[] { return [f]; }\n\
         function h(a: (() => number)[]): number { return a?.[0]?.(); }\n\
         export function got(): number { return h(g()); }",
    ),
    (
        "non_empty_index_argument",
        "function f(): number { return 5; }\n\
         function h(a: (() => number)[]): number { return a?.[0]?.(); }\n\
         export function got(): number { const a: (() => number)[][] = [[f]]; return h(a[0]); }",
    ),
];

#[test]
fn the_array_arguments_with_an_index_in_range_still_build() {
    for (label, source) in ACCEPTED_CALL_PROGRAMS {
        assert_eq!(
            node_got(label, source),
            "5",
            "{label}: node must run the fixture"
        );
        let out = compile(source);
        assert!(
            !out.has_errors(),
            "{label}: the AOT compiler must still accept this source; got {:?}",
            out.diagnostics
        );
        let Some(rust) = out.rust_source else {
            panic!("{label}: an accepted source must emit rust");
        };
        check_generated_crate(label, &rust);
    }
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

fn assert_same_result(label: &str, body: &str) {
    let source = nullish_wrapper(body);
    assert_eq!(
        node_got(label, &source),
        "5",
        "{label}: node must run the fixture"
    );
    let out = compile(&source);
    let message = e0416_message(&out, label);
    assert!(
        message.contains("would compute the same result"),
        "{label}: the dead branch never produces the missing nullish kind, so the message must say \
         the result is the same; got: {message}"
    );
    assert!(
        !message.contains("would compute a different result"),
        "{label}: the dead branch never produces the missing nullish kind; got: {message}"
    );
}

fn assert_different_result(label: &str, body: &str) {
    let source = nullish_wrapper(body);
    assert_eq!(
        node_got(label, &source),
        "5",
        "{label}: node must run the fixture"
    );
    assert_different_result_message(label, &source);
}

fn assert_different_result_message(label: &str, source: &str) {
    let out = compile(source);
    let message = e0416_message(&out, label);
    assert!(
        message.contains("would compute a different result"),
        "{label}: the body really produces the missing nullish kind, so the message must claim a \
         different result; got: {message}"
    );
    assert!(
        !message.contains("would compute the same result"),
        "{label}: the body really produces the missing nullish kind; got: {message}"
    );
}

#[test]
fn a_statically_dead_map_get_does_not_claim_a_different_nullish_result() {
    assert_eq!(
        node_probe(
            "map_get_before_set_value",
            "const m = new Map<string, number | null>(); const v = m.get(\"k\"); \
             m.set(\"k\", null); return String(v);"
        ),
        "undefined",
        "node must read `undefined` when the map has no entry yet"
    );
    assert_eq!(
        node_probe(
            "map_get_after_dead_set_value",
            "const m = new Map<string, number | null>(); if (false) { m.set(\"k\", null); } \
             const v = m.get(\"k\"); return String(v);"
        ),
        "undefined",
        "node must read `undefined` when the only write is unreachable"
    );
    for (label, body) in [
        (
            "map_get_before_the_set",
            "const m = new Map<string, number | null>(); const v = m.get(\"k\"); \
             m.set(\"k\", null); return v as number;",
        ),
        (
            "map_get_after_a_dead_set",
            "const m = new Map<string, number | null>(); if (false) { m.set(\"k\", null); } \
             const v = m.get(\"k\"); return v as number;",
        ),
    ] {
        assert_same_result(label, body);
    }
}

#[test]
fn a_dead_statically_falsy_condition_does_not_claim_a_different_nullish_result() {
    for (label, body) in [
        (
            "if_bigint_zero",
            "if (0n) { const o = {v: null}; return o.v; } return 5;",
        ),
        (
            "if_void_zero",
            "if (void 0) { const o = {v: null}; return o.v; } return 5;",
        ),
        (
            "if_arithmetic_zero",
            "if (1 - 1) { const o = {v: null}; return o.v; } return 5;",
        ),
        (
            "if_nan_strict_equal",
            "if (NaN === NaN) { const o = {v: null}; return o.v; } return 5;",
        ),
        (
            "if_conjunction_with_false",
            "if (true && false) { const o = {v: null}; return o.v; } return 5;",
        ),
        (
            "switch_string_without_a_match",
            "switch (\"x\") { case \"y\": { const o = {v: null}; return o.v; } } return 5;",
        ),
    ] {
        assert_same_result(label, body);
    }
}

#[test]
fn a_nested_map_get_that_really_is_nullish_still_claims_a_different_result() {
    assert_eq!(
        node_probe(
            "nested_map_get_value",
            "const inner = new Map<string, number | null>(); inner.set(\"a\", null); \
             const m = new Map<string, Map<string, number | null>>(); m.set(\"k\", inner); \
             const y = m.get(\"k\")?.get(\"a\"); return String(y);"
        ),
        "null",
        "node must read the stored `null` through the nested map"
    );
    assert_different_result(
        "nested_map_get",
        "const inner = new Map<string, number | null>(); inner.set(\"a\", null); \
         const m = new Map<string, Map<string, number | null>>(); m.set(\"k\", inner); \
         const y = m.get(\"k\")?.get(\"a\"); return y as number;",
    );
    for (label, body) in [
        (
            "nested_weakmap_get",
            "const inner = new WeakMap<string, number | null>(); inner.set(\"a\", null); \
             const m = new WeakMap<string, WeakMap<string, number | null>>(); m.set(\"k\", inner); \
             const y = m.get(\"k\")?.get(\"a\"); return y as number;",
        ),
        (
            "nested_readonly_map_get",
            "const inner = new ReadonlyMap<string, number | null>(); inner.set(\"a\", null); \
             const m = new ReadonlyMap<string, ReadonlyMap<string, number | null>>(); \
             m.set(\"k\", inner); const y = m.get(\"k\")?.get(\"a\"); return y as number;",
        ),
    ] {
        assert_different_result_message(label, &nullish_wrapper(body));
    }
}

#[test]
fn the_statically_live_nullish_cases_still_claim_a_different_result() {
    for (label, body) in [
        (
            "if_non_empty_string",
            "if (\"x\") { const o = {v: null}; return o.v; } return 5;",
        ),
        (
            "if_array_literal",
            "if ([]) { const o = {v: null}; return o.v; } return 5;",
        ),
        (
            "if_object_literal",
            "if ({}) { const o = {v: null}; return o.v; } return 5;",
        ),
        (
            "if_symbol_call",
            "if (Symbol()) { const o = {v: null}; return o.v; } return 5;",
        ),
        (
            "switch_with_a_matching_case",
            "switch (\"x\") { case \"x\": { const o = {v: null}; return o.v; } } return 5;",
        ),
        (
            "switch_on_true",
            "switch (true) { case true: { const o = {v: null}; return o.v; } } return 5;",
        ),
        (
            "switch_default",
            "switch (\"x\") { case \"y\": { } default: { const o = {v: null}; return o.v; } } \
             return 5;",
        ),
        (
            "switch_on_a_non_constant_discriminant",
            "switch (g()) { case \"x\": { const o = {v: null}; return o.v; } } return 5;",
        ),
        (
            "map_set_then_get",
            "const m = new Map<string, number | null>(); m.set(\"k\", null); \
             const v = m.get(\"k\"); return v as number;",
        ),
        (
            "map_set_of_a_nullish_local_then_get",
            "const x: number | null = null; const m = new Map<string, number | null>(); \
             m.set(\"k\", x); const v = m.get(\"k\"); return v as number;",
        ),
    ] {
        assert_different_result(label, body);
    }
}
