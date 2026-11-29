use std::time::{Duration, Instant};

use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};
use ts_aot_test_support::run_generated_crate;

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

fn node_output(label: &str, source: &str, expression: &str) -> String {
    let dir = std::env::temp_dir().join(format!("ts_aot_fx_esc6_{}_{label}", std::process::id()));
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
    assert!(
        output.status.success(),
        "node --experimental-strip-types must run the fixture;\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn node_number(label: &str, source: &str, expression: &str) -> f64 {
    let printed = node_output(label, source, expression);
    printed.parse::<f64>().unwrap_or_else(|_| {
        panic!("node --experimental-strip-types must print a number for `{expression}`; got:\n{printed}")
    })
}

fn assert_initializer_matches_node(label: &str, package: &str, source: &str, expected: f64) {
    let printed = node_number(label, source, "got()");
    assert_eq!(
        printed, expected,
        "{label}: node --experimental-strip-types must print the documented value {expected}"
    );
    let out = compile(source);
    assert!(
        !out.has_errors(),
        "{label}: node returns {expected} here, but the AOT compiler refuses the initializer: {:?}",
        out.diagnostics
    );
    let rust = out.rust_source.expect("rust_source");
    let main = format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\n\
         struct NoHost;\nimpl Host for NoHost {{}}\n\n\
         fn main() {{\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    \
         assert_eq!({package}::got(&ctx), {expected:?}_f64, \"{label} must produce the value node \
         --experimental-strip-types produces\");\n    println!(\"ok\");\n}}\n"
    );
    let stdout = run_generated_crate(package, &rust, &main);
    assert!(stdout.contains("ok"), "got stdout:\n{stdout}");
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

const THROWING_CLOSURE: &str = "const f = (): number => { throw 1; };";

fn throwing_class(body: &str) -> String {
    format!(
        "class A {{ x: number = (() => {{ {THROWING_CLOSURE} {body} }})(); }}\n\
         export function got(): number {{ try {{ return new A().x; }} catch {{ return 42; }} }}\n"
    )
}

fn returned_closure_class(body: &str) -> String {
    format!(
        "class A {{ x: () => number = (() => {{ {THROWING_CLOSURE} {body} }})(); }}\n\
         export function got(): number {{ try {{ return new A().x(); }} catch {{ return 42; }} }}\n"
    )
}

#[test]
fn a_throwing_closure_reached_through_one_plain_alias_hop_is_refused() {
    for (label, body) in [
        (
            "sequence_one_hop",
            "const g = (0, f); const h = g; return h();",
        ),
        (
            "ternary_one_hop",
            "const g = true ? f : f; const h = g; return h();",
        ),
    ] {
        assert_node_value_and_refusal(
            label,
            &throwing_class(body),
            42.0,
            "contains a closure that throws",
        );
    }
}

#[test]
fn a_throwing_closure_reached_through_a_plain_alias_chain_is_refused() {
    for (label, body) in [
        (
            "sequence_alias_chain",
            "const g = (0, f); const h = g; const k = h; return k();",
        ),
        (
            "sequence_alias_siblings",
            "const g = (0, f); const h = g; const h2 = g; return h() + h2();",
        ),
    ] {
        assert_node_value_and_refusal(
            label,
            &throwing_class(body),
            42.0,
            "contains a closure that throws",
        );
    }
}

#[test]
fn a_throwing_closure_returned_from_an_iife_through_a_type_losing_alias_is_refused() {
    for (label, body) in [
        ("returned_sequence", "const g = (0, f); return g;"),
        ("returned_ternary", "return true ? f : f;"),
    ] {
        assert_node_value_and_refusal(
            label,
            &returned_closure_class(body),
            42.0,
            "contains a closure that throws",
        );
    }
}

const PLAIN_ALIAS_KEEPS_THROWING: &str =
    "const f = (): number => { throw 1; }; const g = f; return g();";
const PLAIN_ALIAS_CHAIN_KEEPS_THROWING: &str =
    "const f = (): number => { throw 1; }; const g = f; const h = g; return h();";
const PLAIN_ARGUMENT_KEEPS_THROWING: &str = "const f = (): number => { throw 1; }; return take(f);";
const RETURNED_CLOSURE_KEEPS_THROWING: &str = "function mk(): () => number { return (): number => { throw 1; }; } const f = mk(); return f();";
const ASSERTED_ALIAS_KEEPS_THROWING: &str =
    "const f = (): number => { throw 1; }; const g = f as () => number; return g();";
const NONNULL_ALIAS_KEEPS_THROWING: &str =
    "const f = (): number => { throw 1; }; const g = f!; return g();";
const COALESCED_ALIAS_KEEPS_THROWING: &str =
    "const f = (): number => { throw 1; }; const g = f ?? f; return g();";
const ORED_ALIAS_KEEPS_THROWING: &str =
    "const f = (): number => { throw 1; }; const g = f || f; return g();";
const PAREN_ALIAS_KEEPS_THROWING: &str =
    "const f = (): number => { throw 1; }; const g = (f); return g();";
const INDEXED_ALIAS_KEEPS_THROWING: &str =
    "const f = (): number => { throw 1; }; const g = [f][0]; return g();";

#[test]
fn the_throwing_closure_shapes_that_stay_typable_keep_their_node_values() {
    let take = "function take(f: () => number): number { return f(); }";
    for (label, package, prelude, body) in [
        (
            "plain_alias",
            "fx_esc6_plain_alias",
            "",
            PLAIN_ALIAS_KEEPS_THROWING,
        ),
        (
            "plain_alias_chain",
            "fx_esc6_plain_alias_chain",
            "",
            PLAIN_ALIAS_CHAIN_KEEPS_THROWING,
        ),
        (
            "plain_argument",
            "fx_esc6_plain_argument",
            take,
            PLAIN_ARGUMENT_KEEPS_THROWING,
        ),
        (
            "returned_closure",
            "fx_esc6_returned_closure",
            "",
            RETURNED_CLOSURE_KEEPS_THROWING,
        ),
        (
            "asserted_alias",
            "fx_esc6_asserted_alias",
            "",
            ASSERTED_ALIAS_KEEPS_THROWING,
        ),
        (
            "nonnull_alias",
            "fx_esc6_nonnull_alias",
            "",
            NONNULL_ALIAS_KEEPS_THROWING,
        ),
        (
            "coalesced_alias",
            "fx_esc6_coalesced_alias",
            "",
            COALESCED_ALIAS_KEEPS_THROWING,
        ),
        (
            "ored_alias",
            "fx_esc6_ored_alias",
            "",
            ORED_ALIAS_KEEPS_THROWING,
        ),
        (
            "paren_alias",
            "fx_esc6_paren_alias",
            "",
            PAREN_ALIAS_KEEPS_THROWING,
        ),
        (
            "indexed_alias",
            "fx_esc6_indexed_alias",
            "",
            INDEXED_ALIAS_KEEPS_THROWING,
        ),
    ] {
        let source = format!(
            "{prelude}\nclass A {{ x: number = (() => {{ {body} }})(); }}\n\
             export function got(): number {{ try {{ return new A().x; }} catch {{ return 42; }} }}\n"
        );
        assert_initializer_matches_node(label, package, &source, 42.0);
    }
}

#[test]
fn an_optional_call_and_a_direct_sequence_alias_stay_refused() {
    assert_node_value_and_refusal(
        "optional_call",
        "class A { x: number = (() => { let f: (() => number) | null = (): number => { throw 1; }; \
         return f?.(); })(); }\n\
         export function got(): number { try { return new A().x; } catch { return 42; } }\n",
        42.0,
        "contains a closure that throws",
    );
    assert_node_value_and_refusal(
        "direct_sequence_alias",
        &throwing_class("const g = (0, f); return g();"),
        42.0,
        "contains a closure that throws",
    );
}

const DECLARED_CLOSURE: &str = "(() => { try { return g(); } catch { return 4; } })";

fn declared_class(init: &str) -> String {
    format!(
        "function g(): number {{ return 5; }}\n\
         class A {{ x: number = (() => {{ {init} return f(); }})(); }}\n\
         export function got(): number {{ try {{ return new A().x; }} catch {{ return 42; }} }}\n"
    )
}

#[test]
fn a_declared_closure_behind_a_value_wrapper_is_refused() {
    let ternary = format!("const c = 1; const f = c ? {DECLARED_CLOSURE} : {DECLARED_CLOSURE};");
    let or = format!("const f = {DECLARED_CLOSURE} || {DECLARED_CLOSURE};");
    let and = format!("const f = {DECLARED_CLOSURE} && {DECLARED_CLOSURE};");
    let coalesce = format!("const f = {DECLARED_CLOSURE} ?? {DECLARED_CLOSURE};");
    for (label, init) in [
        ("declared_ternary", ternary),
        ("declared_or", or),
        ("declared_and", and),
        ("declared_coalesce", coalesce),
    ] {
        assert_node_value_and_refusal(
            label,
            &declared_class(&init),
            5.0,
            "declares a closure whose return type cannot be inferred",
        );
    }
}

#[test]
fn a_declared_closure_inside_an_array_or_an_index_is_refused() {
    let index = format!("const f = [{DECLARED_CLOSURE}][0];");
    let nested =
        format!("const c = 1; const f = c ? [{DECLARED_CLOSURE}][0] : {DECLARED_CLOSURE};");
    for (label, init) in [("declared_index", index), ("declared_nested", nested)] {
        assert_node_value_and_refusal(
            label,
            &declared_class(&init),
            5.0,
            "declares a closure whose return type cannot be inferred",
        );
    }
    let unused = format!(
        "function g(): number {{ return 5; }}\n\
         class A {{ x: number = (() => {{ const f = [{DECLARED_CLOSURE}]; return 5; }})(); }}\n\
         export function got(): number {{ try {{ return new A().x; }} catch {{ return 42; }} }}\n"
    );
    assert_node_value_and_refusal(
        "declared_array_unused",
        &unused,
        5.0,
        "declares a closure whose return type cannot be inferred",
    );
}

const INFERRED_LITERAL_TRY: &str =
    "const f = () => { try { return 5; } catch { return 4; } }; return f();";
const CATCH_RETURNS_A_VALUE: &str =
    "const f = () => { try { throw 1; } catch { return 4; } }; return f();";
const TRY_WITH_A_FINALLY: &str =
    "const f = () => { try { return 5; } catch { return 4; } finally { } }; return f();";
const ANNOTATED_CLOSURE_WITH_A_TRY: &str =
    "const f = (): number => { try { return g(); } catch { return 4; } }; return f();";

#[test]
fn the_closure_declarations_that_stay_typable_keep_their_node_values() {
    for (label, package, prelude, body, expected) in [
        (
            "inferred_literal",
            "fx_esc6_inferred_literal",
            "",
            INFERRED_LITERAL_TRY,
            5.0,
        ),
        (
            "catch_returns",
            "fx_esc6_catch_returns",
            "",
            CATCH_RETURNS_A_VALUE,
            4.0,
        ),
        (
            "try_finally",
            "fx_esc6_try_finally",
            "",
            TRY_WITH_A_FINALLY,
            5.0,
        ),
        (
            "annotated",
            "fx_esc6_annotated",
            "function g(): number { return 5; }",
            ANNOTATED_CLOSURE_WITH_A_TRY,
            5.0,
        ),
    ] {
        let source = format!(
            "{prelude}\nclass A {{ x: number = (() => {{ {body} }})(); }}\n\
             export function got(): number {{ try {{ return new A().x; }} catch {{ return 42; }} }}\n"
        );
        assert_initializer_matches_node(label, package, &source, expected);
    }
}

#[test]
fn the_provenance_resolvers_terminate_on_self_referential_initializers() {
    let cases = [
        (
            "self_sequence",
            "class A { x: number = (() => { const a = (0, a); return 1; })(); }\n\
             export function got(): number { return 5; }\n",
        ),
        (
            "self_mutual",
            "class A { x: number = (() => { const a = (0, b); const b = (0, a); return 1; })(); }\n\
             export function got(): number { return 5; }\n",
        ),
        (
            "self_ternary",
            "class A { x: number = (() => { const a = true ? a : a; return 1; })(); }\n\
             export function got(): number { return 5; }\n",
        ),
    ];
    for (label, source) in cases {
        let start = Instant::now();
        let out = compile(source);
        let elapsed = start.elapsed();
        println!("{label}: {elapsed:?}");
        assert!(
            elapsed < Duration::from_secs(10),
            "{label}: the provenance resolver must terminate promptly; took {elapsed:?}"
        );
        assert!(
            !out.has_errors(),
            "{label}: a self-referential alias must not be reported as an error; got {:?}",
            out.diagnostics
        );
    }
    let start = Instant::now();
    let out = compile(
        "function g(): number { return 5; }\n\
         class A { x: number = (() => { const a = a ? (() => { try { return g(); } catch { return 4; } }) \
         : (() => { try { return g(); } catch { return 4; } }); return 5; })(); }\n\
         export function got(): number { try { return new A().x; } catch { return 42; } }\n",
    );
    let elapsed = start.elapsed();
    println!("self_declared: {elapsed:?}");
    assert!(
        elapsed < Duration::from_secs(10),
        "self_declared: the declaration walk must terminate promptly; took {elapsed:?}"
    );
    let diagnostic = e0416(&out, "self_declared");
    assert!(
        diagnostic
            .message
            .contains("declares a closure whose return type cannot be inferred"),
        "self_declared: got: {}",
        diagnostic.message
    );
    assert!(
        out.rust_source.is_none(),
        "self_declared: a refused source must not emit rust"
    );
}
