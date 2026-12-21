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

fn compile_script(source: &str) -> DriverOutput {
    Driver::new().compile_source(
        "test.ts",
        source,
        &CompileOptions {
            emit: EmitStage::Rust,
            module: false,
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

fn run_node(label: &str, file_name: &str, contents: &str, strip_types: bool) -> String {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_rd62_{}_{}_{}",
        std::process::id(),
        label,
        counter
    ));
    std::fs::create_dir_all(&dir).expect("create the node fixture directory");
    let _directory = NodeFixtureDirectory(dir.clone());
    let file = dir.join(file_name);
    std::fs::write(&file, contents).expect("write the node fixture");
    let mut command = std::process::Command::new("node");
    if strip_types {
        command.arg("--experimental-strip-types");
    }
    let output = command.arg(&file).output().expect("run node");
    assert!(
        output.status.success(),
        "{label}: node must run the fixture;\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn node_ts(label: &str, source: &str) -> String {
    run_node(
        label,
        "fixture.ts",
        &format!("{source}\nconsole.log(String(got()));\n"),
        true,
    )
}

fn node_js(label: &str, script: &str) -> String {
    run_node(label, "fixture.mjs", &format!("{script}\n"), false)
}

fn aot_number(package: &str, rust: &str, init: bool) -> String {
    let init_call = if init {
        format!("{package}::__ts_aot_init();")
    } else {
        String::new()
    };
    let main = format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\nstruct NoHost;\nimpl Host for NoHost {{}}\n\n\
         fn main() {{\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    {init_call}\n    \
         println!(\"{{}}\", {package}::got(&ctx));\n}}\n"
    );
    let stdout = run_generated_crate(package, rust, &main);
    stdout.lines().last().unwrap_or_default().trim().to_owned()
}

const CATCH_CASES: &[(&str, &str, &str)] = &[
    (
        "rd62_catch_string_into_number",
        "export function got(): number { try { throw \"boom\"; } catch (e: number) { return 1; } }",
        "1",
    ),
    (
        "rd62_catch_bool_into_number",
        "export function got(): number { try { throw true; } catch (e: number) { return 1; } }",
        "1",
    ),
    (
        "rd62_catch_undefined_into_number",
        "export function got(): number { try { throw undefined; } catch (e: number) { return 1; } }",
        "1",
    ),
    (
        "rd62_catch_null_into_number",
        "export function got(): number { try { throw null; } catch (e: number) { return 1; } }",
        "1",
    ),
    (
        "rd62_catch_number_into_string",
        "export function got(): number { try { throw 7; } catch (e: string) { return 1; } }",
        "1",
    ),
    (
        "rd62_catch_string_into_string",
        "export function got(): number { try { throw \"ab\"; } catch (e: string) { return e.length; } }",
        "2",
    ),
    (
        "rd62_catch_number_matching",
        "export function got(): number { try { throw 7; } catch (e: number) { return e; } }",
        "7",
    ),
    (
        "rd62_catch_boolean_matching",
        "export function got(): number { try { throw true; } catch (e: boolean) { return e ? 1 : 0; } }",
        "1",
    ),
    (
        "rd62_catch_nested",
        "export function got(): number { try { throw \"x\"; } catch (e: number) { try { throw \"y\"; } catch (f: number) { return 2; } } }",
        "2",
    ),
    (
        "rd62_catch_rethrow",
        "export function got(): number { try { throw \"x\"; } catch (e: number) { try { throw e; } catch (f: number) { return 3; } } }",
        "3",
    ),
];

#[test]
fn a_convertible_typed_catch_binding_matches_node_instead_of_aborting() {
    for (label, source, expected) in CATCH_CASES {
        assert_eq!(
            node_ts(label, source),
            *expected,
            "{label}: the node oracle must print {expected}"
        );
        let rust = rust_of(source);
        assert_eq!(
            aot_number(label, &rust, false),
            *expected,
            "{label}: the generated crate must convert the extractable payload, run the handler, \
             and print {expected} instead of aborting; rust:\n{rust}"
        );
    }
}

#[test]
fn throwing_an_object_into_a_typed_catch_binding_is_refused_at_compile_time() {
    let out = compile(
        "export function got(): number { try { throw { a: 1 }; } catch (e: number) { return 1; } }",
    );
    let message = out
        .diagnostics
        .errors()
        .find(|diagnostic| diagnostic.code.as_str() == "E0300")
        .map_or_else(
            || {
                panic!(
                    "the object throw must be refused with E0300; got {:?}",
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

const FOR_IN_CASES: &[(&str, &str, &str)] = &[
    (
        "rd62_for_in_lengths",
        "export function got(): number { let c = 0; for (const k in [10, 20]) { c = c + k.length; } return c; }",
        "2",
    ),
    (
        "rd62_for_in_key_match",
        "export function got(): number { let c = 0; for (const k in [10, 20]) { if (k === \"1\") { c = 5; } } return c; }",
        "5",
    ),
    (
        "rd62_for_in_break",
        "export function got(): number { let c = 0; for (const k in [10, 20, 30]) { if (k === \"1\") { break; } c = c + 1; } return c; }",
        "1",
    ),
    (
        "rd62_for_in_continue",
        "export function got(): number { let c = 0; for (const k in [10, 20, 30]) { if (k === \"1\") { continue; } c = c + 1; } return c; }",
        "2",
    ),
    (
        "rd62_for_in_empty",
        "export function got(): number { let c = 0; const a: number[] = []; for (const k in a) { c = c + 1; } return c; }",
        "0",
    ),
    (
        "rd62_for_in_optional_element",
        "export function got(): number { let c = 0; const a: (number | undefined)[] = [1, undefined, 3]; for (const k in a) { c = c + 1; } return c; }",
        "3",
    ),
    (
        "rd62_for_in_nested_arrays",
        "export function got(): number { let c = 0; const a = [[1], [2]]; for (const k in a) { c = c + k.length; } return c; }",
        "2",
    ),
    (
        "rd62_for_in_object",
        "export function got(): number { let c = 0; const o = { a: 1, b: 2 }; for (const k in o) { c = c + 1; } return c; }",
        "2",
    ),
    (
        "rd62_for_in_object_key_match",
        "export function got(): number { let c = 0; const o = { a: 1, b: 2 }; for (const k in o) { if (k === \"b\") { c = 7; } } return c; }",
        "7",
    ),
    (
        "rd62_for_in_index_zero",
        "export function got(): number { let c = 0; for (const k in [10, 20]) { if (k === \"0\") { c = 9; } } return c; }",
        "9",
    ),
];

#[test]
fn a_for_in_over_an_array_yields_the_index_keys() {
    for (label, source, expected) in FOR_IN_CASES {
        assert_eq!(
            node_ts(label, source),
            *expected,
            "{label}: the node oracle must print {expected}"
        );
        let rust = rust_of(source);
        assert_eq!(
            aot_number(label, &rust, false),
            *expected,
            "{label}: the generated crate must print {expected}; rust:\n{rust}"
        );
    }
}

const TOP_LEVEL_CONST_CASES: &[(&str, &str, &str)] = &[
    (
        "rd62_const_add",
        "export const n = 1 + 2; export function got(): number { return n * 2; }",
        "6",
    ),
    (
        "rd62_const_string_add",
        "export const n = \"a\" + \"b\"; export function got(): number { return n.length; }",
        "2",
    ),
    (
        "rd62_const_compare",
        "export const n = 1 < 2; export function got(): number { return n ? 1 : 0; }",
        "1",
    ),
    (
        "rd62_const_call_before",
        "function mk(): number { return 10; } export const n = mk(); export function got(): number { return n; }",
        "10",
    ),
    (
        "rd62_const_call_after",
        "export const n = mk(); function mk(): number { return 10; } export function got(): number { return n; }",
        "10",
    ),
    (
        "rd62_const_ternary",
        "export const n = true ? 5 : 7; export function got(): number { return n; }",
        "5",
    ),
    (
        "rd62_const_array",
        "export const n = [1, 2]; export function got(): number { return n[0]; }",
        "1",
    ),
    (
        "rd62_const_object",
        "export const n = { x: 3 }; export function got(): number { return n.x; }",
        "3",
    ),
];

#[test]
fn a_top_level_const_initializer_keeps_its_type_and_value() {
    for (label, source, expected) in TOP_LEVEL_CONST_CASES {
        assert_eq!(
            node_ts(label, source),
            *expected,
            "{label}: the node oracle must print {expected}"
        );
        let rust = rust_of(source);
        assert_eq!(
            aot_number(label, &rust, true),
            *expected,
            "{label}: the generated crate must print {expected}; rust:\n{rust}"
        );
    }
}

const NAMESPACE_CONST_CASES: &[(&str, &str, &str, &str)] = &[
    (
        "rd62_ns_add",
        "namespace N { export const n = 1 + 2; } export function got(): number { return N.n * 2; }",
        "var N; (function (N) { N.n = 1 + 2; })(N || (N = {})); function got() { return N.n * 2; } console.log(String(got()));",
        "6",
    ),
    (
        "rd62_ns_string_add",
        "namespace N { export const n = \"a\" + \"b\"; } export function got(): number { return N.n.length; }",
        "var N; (function (N) { N.n = \"a\" + \"b\"; })(N || (N = {})); function got() { return N.n.length; } console.log(String(got()));",
        "2",
    ),
    (
        "rd62_ns_compare",
        "namespace N { export const n = 1 < 2; } export function got(): number { return N.n ? 1 : 0; }",
        "var N; (function (N) { N.n = 1 < 2; })(N || (N = {})); function got() { return N.n ? 1 : 0; } console.log(String(got()));",
        "1",
    ),
    (
        "rd62_ns_call_before",
        "namespace N { function mk(): number { return 10; } export const n = mk(); } export function got(): number { return N.n; }",
        "var N; (function (N) { function mk() { return 10; } N.n = mk(); })(N || (N = {})); function got() { return N.n; } console.log(String(got()));",
        "10",
    ),
    (
        "rd62_ns_call_after",
        "namespace N { export const n = mk(); function mk(): number { return 10; } } export function got(): number { return N.n; }",
        "var N; (function (N) { N.n = mk(); function mk() { return 10; } })(N || (N = {})); function got() { return N.n; } console.log(String(got()));",
        "10",
    ),
    (
        "rd62_ns_ternary",
        "namespace N { export const n = true ? 5 : 7; } export function got(): number { return N.n; }",
        "var N; (function (N) { N.n = true ? 5 : 7; })(N || (N = {})); function got() { return N.n; } console.log(String(got()));",
        "5",
    ),
    (
        "rd62_ns_array",
        "namespace N { export const n = [1, 2]; } export function got(): number { return N.n[0]; }",
        "var N; (function (N) { N.n = [1, 2]; })(N || (N = {})); function got() { return N.n[0]; } console.log(String(got()));",
        "1",
    ),
    (
        "rd62_ns_object",
        "namespace N { export const n = { x: 3 }; } export function got(): number { return N.n.x; }",
        "var N; (function (N) { N.n = { x: 3 }; })(N || (N = {})); function got() { return N.n.x; } console.log(String(got()));",
        "3",
    ),
];

#[test]
fn a_namespace_const_initializer_keeps_its_type_and_value() {
    for (label, source, oracle, expected) in NAMESPACE_CONST_CASES {
        assert_eq!(
            node_js(label, oracle),
            *expected,
            "{label}: the JavaScript lowering oracle must print {expected}"
        );
        let rust = rust_of(source);
        assert_eq!(
            aot_number(label, &rust, true),
            *expected,
            "{label}: the generated crate must print {expected}; rust:\n{rust}"
        );
    }
}

const GENERIC_CASES: &[(&str, &str, &str, &str)] = &[
    (
        "rd62_generic_t_array",
        "function wrap<T>(x: T): T[] { const out: T[] = [x]; return out; } export function got(): number { return wrap<number>(5)[0]; }",
        "function wrap(x) { const out = [x]; return out; } console.log(String(wrap(5)[0]));",
        "5",
    ),
    (
        "rd62_generic_t_array_empty",
        "function wrap<T>(x: T): T[] { const out: T[] = []; out.push(x); return out; } export function got(): number { return wrap<number>(5)[0]; }",
        "function wrap(x) { const out = []; out.push(x); return out; } console.log(String(wrap(5)[0]));",
        "5",
    ),
    (
        "rd62_generic_t_matrix",
        "function wrap<T>(x: T): T[][] { const out: T[][] = [[x]]; return out; } export function got(): number { return wrap<number>(5)[0][0]; }",
        "function wrap(x) { const out = [[x]]; return out; } console.log(String(wrap(5)[0][0]));",
        "5",
    ),
    (
        "rd62_generic_t_optional",
        "function wrap<T>(x: T): T | undefined { const out: T | undefined = x; return out; } export function got(): number { return wrap<number>(5) ?? 0; }",
        "function wrap(x) { const out = x; return out; } console.log(String(wrap(5) ?? 0));",
        "5",
    ),
    (
        "rd62_generic_namespace",
        "namespace N { export function wrap<T>(x: T): T[] { const out: T[] = [x]; return out; } } export function got(): number { return N.wrap<number>(5)[0]; }",
        "var N; (function (N) { function wrap(x) { const out = [x]; return out; } N.wrap = wrap; })(N || (N = {})); console.log(String(N.wrap(5)[0]));",
        "5",
    ),
    (
        "rd62_generic_method",
        "class C { m<T>(x: T): T[] { const out: T[] = [x]; return out; } } export function got(): number { return new C().m<number>(5)[0]; }",
        "class C { m(x) { const out = [x]; return out; } } console.log(String(new C().m(5)[0]));",
        "5",
    ),
];

#[test]
fn a_generic_returning_an_array_of_its_type_parameter_compiles_and_runs() {
    for (label, source, oracle, expected) in GENERIC_CASES {
        assert_eq!(
            node_js(label, oracle),
            *expected,
            "{label}: the JavaScript lowering oracle must print {expected}"
        );
        let rust = rust_of(source);
        assert_eq!(
            aot_number(label, &rust, false),
            *expected,
            "{label}: the generated crate must print {expected}; rust:\n{rust}"
        );
    }
}

#[test]
fn a_script_mode_program_marks_the_runtime_for_its_only_helpers() {
    let source = "function write(a: number[]): number { a[0] = 5; return 1; }\n";
    let out = compile_script(source);
    assert!(
        !out.has_errors(),
        "the script-mode source must compile; got {:?}",
        out.diagnostics
    );
    let rust = out
        .rust_source
        .expect("emit-rust must populate rust_source");
    assert!(
        rust.contains("__ts_aot_array_set"),
        "the array setter must be emitted; got:\n{rust}"
    );
    assert!(
        rust.contains("use ts_aot_runtime :: *"),
        "a script-mode program whose only runtime need is the array setter must import the runtime \
         glob, otherwise the generated crate fails with E0425; got:\n{rust}"
    );
    let stdout = run_generated_crate("rd62_script_helpers", &rust, "fn main() {}\n");
    let _ = stdout;
}

#[test]
fn a_spread_that_would_fill_a_fixed_parameter_is_refused_by_name() {
    let source = "function f(a: number, ...rest: number[]): number { return a + rest.length; }\n\
                  export function got(): number { const arr: number[] = [1, 2]; return f(...arr, 9); }\n";
    assert_eq!(
        node_ts("rd62_spread_fixed", source),
        "3",
        "node spreads the array into the fixed parameter and the rest parameter"
    );
    let out = compile(source);
    let message = out
        .diagnostics
        .errors()
        .find(|diagnostic| diagnostic.code.as_str() == "E0500")
        .map_or_else(
            || {
                panic!(
                    "the misplaced spread must be refused with E0500; got {:?}",
                    out.diagnostics
                )
            },
            |diagnostic| diagnostic.message.clone(),
        );
    assert!(
        message.contains("spread argument"),
        "the refusal must name the spread; got {message}"
    );
    assert!(
        !out.diagnostics
            .errors()
            .any(|diagnostic| diagnostic.code.as_str() == "E0430"),
        "the refusal must not be the misleading array-element E0430; got {:?}",
        out.diagnostics
    );
    assert!(out.rust_source.is_none(), "a refused source must not emit");
}

#[test]
fn a_trailing_spread_into_the_rest_parameter_still_compiles() {
    let source = "function f(a: number, ...rest: number[]): number { return a + rest.length; }\n\
                  export function got(): number { const values: number[] = [1, 2, 3]; return f(5, ...values); }\n";
    assert_eq!(node_ts("rd62_spread_rest", source), "8");
    let rust = rust_of(source);
    assert_eq!(
        aot_number("rd62_spread_rest", &rust, false),
        "8",
        "a trailing spread that supplies the rest parameter must keep working"
    );
}
