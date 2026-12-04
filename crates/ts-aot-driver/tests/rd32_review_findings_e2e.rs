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

fn main_that_prints(package: &str) -> String {
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\n\
         struct NoHost;\n\
         impl Host for NoHost {{}}\n\n\
         fn main() {{\n    \
         let host = NoHost;\n    \
         let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    \
         println!(\"{{}}\", {package}::got(&ctx));\n}}\n"
    )
}

fn main_that_prints_after_module_init(package: &str) -> String {
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\n\
         struct NoHost;\n\
         impl Host for NoHost {{}}\n\n\
         fn main() {{\n    \
         {package}::__ts_aot_init();\n    \
         let host = NoHost;\n    \
         let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    \
         println!(\"{{}}\", {package}::got(&ctx));\n}}\n"
    )
}

fn run_node(label: &str, source: &str) -> std::process::Output {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_rd32_review_{}_{}_{}",
        std::process::id(),
        label,
        counter
    ));
    std::fs::create_dir_all(&dir).expect("create the node fixture directory");
    let _directory = NodeFixtureDirectory(dir.clone());
    let file = dir.join("fixture.ts");
    std::fs::write(&file, format!("{source}\nconsole.log(String(got()));\n"))
        .expect("write the node fixture");
    std::process::Command::new("node")
        .arg("--experimental-strip-types")
        .arg(&file)
        .output()
        .expect("run node --experimental-strip-types")
}

fn node_prints(label: &str, source: &str) -> String {
    let output = run_node(label, source);
    assert!(
        output.status.success(),
        "{label}: node --experimental-strip-types must run the fixture;\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn run_and_normalize_with_main(label: &str, source: &str, expected: &str, main: &str) {
    assert_eq!(
        node_prints(label, source),
        expected,
        "{label}: `node --experimental-strip-types` v26.13.1 prints {expected} for this source"
    );
    let rust = rust_of(source);
    let stdout = run_generated_crate(label, &rust, main);
    let printed = stdout.lines().last().unwrap_or_default().trim().to_owned();
    assert_eq!(
        printed, expected,
        "{label}: the generated crate must print {expected}; got `{printed}` with stdout:\n{stdout}"
    );
}

fn run_and_normalize(label: &str, source: &str, expected: &str) {
    run_and_normalize_with_main(label, source, expected, &main_that_prints(label));
}

fn run_and_normalize_after_module_init(label: &str, source: &str, expected: &str) {
    run_and_normalize_with_main(
        label,
        source,
        expected,
        &main_that_prints_after_module_init(label),
    );
}

fn assert_refused_with(label: &str, source: &str, expected_code: &str, node_value: &str) {
    assert_eq!(
        node_prints(label, source),
        node_value,
        "{label}: `node --experimental-strip-types` v26.13.1 prints {node_value} for this source, \
         which this target cannot reproduce, so the source must be refused"
    );
    let out = compile(source);
    let codes: Vec<&str> = out
        .diagnostics
        .errors()
        .map(|diagnostic| diagnostic.code.as_str())
        .collect();
    assert!(
        codes.contains(&expected_code),
        "{label}: the source must be refused with {expected_code}; got {codes:?} with diagnostics \
         {:?}",
        out.diagnostics
    );
    assert!(
        out.rust_source.is_none(),
        "{label}: a refused source must not emit Rust; got:\n{:?}",
        out.rust_source
    );
}

fn assert_aborts_with(label: &str, source: &str, node_value: &str, needle: &str) {
    assert_eq!(
        node_prints(label, source),
        node_value,
        "{label}: `node --experimental-strip-types` v26.13.1 prints {node_value} for this source, \
         which this target cannot reproduce, so the crate must abort instead of truncating"
    );
    let rust = rust_of(source);
    let output = run_generated_crate_output(label, &rust, &main_that_prints(label));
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

const ELEMENT_WRITE: &str = "export function got(): i64 { const a = [1, 2, 3]; a[0] = 9; \
     const b: i64[] = a; return b[0]; }";

const CLOSURE_WRITE: &str = "export function got(): i64 { const a = [1, 2, 3]; \
     const f = () => { a[0] = 9; }; f(); const b: i64[] = a; return b[0]; }";

const CALL_WRITE: &str = "let a: number[] = [1, 2, 3]; function f(): void { a[0] = 9; } \
     export function got(): i64 { f(); const b: i64[] = a; return b[0]; }";

const PUSH_WRITE: &str = "export function got(): i64 { const a = [1, 2, 3]; a.push(4); \
     const b: i64[] = a; return b[3]; }";

const SECOND_ANNOTATION: &str = "export function got(): i64 { const a = [1, 2, 3]; \
     const b: i64[] = a; a[0] = 9; const c: i64[] = a; return c[0]; }";

const ARGUMENT: &str = "function f(a: i64[]): i64 { return a[1]; } \
     export function got(): i64 { const x = [1, 2, 3]; return f(x); }";

const RETURN: &str = "function f(): i64[] { const x = [1, 2, 3]; return x; } \
     export function got(): i64 { return f()[2]; }";

const ASSERTION: &str = "export function got(): i64 { const a = [1, 2, 3]; \
     const b = a as i64[]; return b[0]; }";

const SPREAD_LOCAL: &str = "export function got(): i64 { const a = [1, 2]; \
     const b: i64[] = [...a]; return b[0]; }";

const SPREAD_LITERAL: &str = "export function got(): i64 { const b: i64[] = [...[1, 2]]; \
     return b[0]; }";

const REVERSE: &str = "export function got(): number { const a: i64[] = [1, 2, 3]; \
     const b: number[] = a; return b[1]; }";

const TERNARY: &str = "export function got(): i64 { const a = [1, 2]; \
     const b: i64[] = 1 > 0 ? a : [3, 4]; return b[1]; }";

const NESTED: &str = "export function got(): i64 { const a = [[1, 2]]; const b: i64[][] = a; \
     return b[0][0]; }";

const NESTED_DEEP: &str = "export function got(): i64 { const a = [[[1, 2]]]; \
     const b: i64[][][] = a; return b[0][0][1]; }";

const NON_INTEGRAL: &str = "export function got(): i64 { const a = [1.5, 2]; \
     const b: i64[] = a; return b[0]; }";

const LENGTH_INDEX_REBIND: &str = "export function got(): number { let arr: number[] = [1,2,3]; \
     const f = (): number => { arr.length = 0; arr = [9,8,7]; return 0; }; return arr[f()]; }";

const LENGTH_INDEX_PLAIN: &str = "export function got(): number { let arr: number[] = [1,2,3]; \
     const f = (): number => { arr.length = 0; return 0; }; return arr[f()]; }";

#[test]
fn an_i64_annotation_observes_every_mutation_of_the_local() {
    run_and_normalize("rd32_i64_element_write", ELEMENT_WRITE, "9");
    run_and_normalize("rd32_i64_closure_write", CLOSURE_WRITE, "9");
    run_and_normalize_after_module_init("rd32_i64_call_write", CALL_WRITE, "9");
    run_and_normalize("rd32_i64_push", PUSH_WRITE, "4");
    run_and_normalize("rd32_i64_second_annotation", SECOND_ANNOTATION, "9");
}

#[test]
fn an_i64_annotation_coerces_the_array_the_value_has_at_that_point() {
    run_and_normalize("rd32_i64_argument", ARGUMENT, "2");
    run_and_normalize("rd32_i64_return", RETURN, "3");
    run_and_normalize("rd32_i64_assertion", ASSERTION, "1");
    run_and_normalize("rd32_i64_spread_local", SPREAD_LOCAL, "1");
    run_and_normalize("rd32_i64_spread_literal", SPREAD_LITERAL, "1");
    run_and_normalize("rd32_i64_reverse", REVERSE, "2");
    run_and_normalize("rd32_i64_ternary", TERNARY, "2");
}

#[test]
fn a_nested_numeric_array_annotation_is_coerced_element_wise() {
    run_and_normalize("rd32_i64_nested", NESTED, "1");
    run_and_normalize("rd32_i64_nested_deep", NESTED_DEEP, "2");
}

#[test]
fn a_non_integral_element_aborts_instead_of_truncating() {
    assert_aborts_with("rd32_i64_non_integral", NON_INTEGRAL, "1.5", "RangeError");
}

#[test]
fn an_array_length_write_in_the_index_key_is_refused() {
    assert_refused_with(
        "rd32_length_index_rebind",
        LENGTH_INDEX_REBIND,
        "E0427",
        "undefined",
    );
    assert_refused_with(
        "rd32_length_index_plain",
        LENGTH_INDEX_PLAIN,
        "E0427",
        "undefined",
    );
}
