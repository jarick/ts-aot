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
        "ts_aot_rd31_review_{}_{}_{}",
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

const I64_ARRAY_ANNOTATED_LOCAL: &str = "export function got(): i64 { const a = [1, 2, 3]; \
     const b: i64[] = a; return b[0]; }";

const I64_ARRAY_ARGUMENT: &str = "function f(a: i64[]): i64 { return a[1]; } \
     export function got(): i64 { const x = [1, 2, 3]; return f(x); }";

const I64_ARRAY_RETURN: &str = "function f(): i64[] { const x = [1, 2, 3]; return x; } \
     export function got(): i64 { return f()[2]; }";

const I64_ARRAY_ASSERTION: &str = "export function got(): i64 { const a = [1, 2, 3]; \
     const b = a as i64[]; return b[0]; }";

const I64_ARRAY_PUSH: &str = "export function got(): i64 { const x = [1, 2, 3]; \
     const b: i64[] = x; b.push(4); return b[3]; }";

const I64_ARRAY_DIRECT_LITERAL: &str = "export function got(): i64 { const b: i64[] = [1, 2, 3]; \
     return b[1]; }";

const NUMBER_ARRAY_ANNOTATED_LOCAL: &str = "export function got(): number { const a = [1, 2, 3]; \
     const b: number[] = a; return b[0]; }";

const NUMBER_ARRAY_ANNOTATED_MUTATION: &str = "export function got(): number { \
     const a = [1, 2, 3]; const b: number[] = a; b[1] = 2.5; return b[1]; }";

const NUMBER_ARRAY_FRACTIONAL_PUSH: &str = "export function got(): number { \
     const a = [1, 2, 3]; a.push(0.5); return a[3]; }";

const NUMBER_ARRAY_UNANNOTATED_ARGUMENT: &str = "function f(a: number[]): number { return a[0]; } \
     export function got(): number { const x = [1, 2, 3]; return f(x); }";

const DECLARE_STATIC_PLAIN_WRITE: &str = "class C { declare static x: number; } \
     export function got(): number { C.x = 5; return 1; }";

const DECLARE_STATIC_PLAIN_WRITE_IN_FUNCTION: &str = "class C { declare static x: number; } \
     function f(): void { C.x = 5; } export function got(): number { f(); return 7; }";

const DECLARE_STATIC_PLAIN_READ: &str = "class C { declare static x: number; } \
     export function got(): number { return C.x === undefined ? 111 : 999; }";

const DECLARE_STATIC_QUESTION_READ: &str = "class C { declare static x?: number; } \
     export function got(): number { return C.x === undefined ? 111 : 999; }";

const DECLARE_STATIC_QUESTION_LOCAL: &str = "class C { declare static x?: number; } \
     export function got(): number { const y = C.x; return y === undefined ? 111 : 999; }";

const STATIC_QUESTION_READ: &str = "class C { static x?: number; } \
     export function got(): number { return C.x === undefined ? 111 : 999; }";

const STATIC_QUESTION_WRITE: &str = "class C { static x?: number; } \
     export function got(): number { C.x = 5; return C.x === undefined ? 111 : 999; }";

const STATIC_QUESTION_INITIALIZED: &str = "class C { static x?: number = 5; } \
     export function got(): number { return C.x === undefined ? 111 : 999; }";

const NESTED_INDEX_REBIND_ZERO: &str = "export function got(): number { \
     const rows: number[][] = [[1, 2], [3, 4]]; \
     const f = (): number => { rows[0] = [9, 8, 7]; return 0; }; return rows[0][f()]; }";

const NESTED_INDEX_REBIND_ONE: &str = "export function got(): number { \
     const rows: number[][] = [[1, 2], [3, 4]]; \
     const f = (): number => { rows[0] = [9, 8, 7]; return 1; }; return rows[0][f()]; }";

const NESTED_INDEX_IN_PLACE_WRITE: &str = "export function got(): number { \
     let arr: number[] = [1, 2, 3]; \
     const f = (): number => { arr[1] = 99; return 1; }; return arr[f()]; }";

const NESTED_INDEX_IN_PLACE_WRITE_AND_REBIND: &str = "export function got(): number { \
     const rows: number[][] = [[1, 2], [3, 4]]; \
     const f = (): number => { rows[0][1] = 99; rows[0] = [9, 8, 7]; return 1; }; \
     return rows[0][f()]; }";

const UNRELATED_GLOBAL_ELEMENT_WRITE: &str = "let arr: number[] = [1, 2, 3]; \
     let other: number[] = [0]; \
     function m(): number { other[0] = 99; arr = [9, 8, 7]; return 1; } \
     export function got(): number { return arr[m()]; }";

const UNRELATED_GLOBAL_ELEMENT_WRITE_IN_CLOSURE: &str = "let arr: number[] = [1, 2, 3]; \
     let other: number[] = [0]; \
     export function got(): number { \
     const f = (): number => { other[0] = 99; arr = [9, 8, 7]; return 1; }; return arr[f()]; }";

const NEGATED_LOCAL_FRACTIONAL_PUSH: &str = "export function got(): number { const x = 3; \
     const a = [-x]; a.push(0.5); return a[1]; }";

const NEGATED_LOCAL_VALUE: &str = "export function got(): number { const x = 3; \
     const a = [-x]; return a[0]; }";

const NEGATED_LOCAL_I64_CONTEXT: &str = "export function got(): i64 { const x = 3; \
     const b: i64[] = [-x]; return b[0]; }";

#[test]
fn an_inferred_integer_array_reaches_an_i64_array_context() {
    run_and_normalize(
        "rd31_i64_array_annotated_local",
        I64_ARRAY_ANNOTATED_LOCAL,
        "1",
    );
    run_and_normalize("rd31_i64_array_argument", I64_ARRAY_ARGUMENT, "2");
    run_and_normalize("rd31_i64_array_return", I64_ARRAY_RETURN, "3");
    run_and_normalize("rd31_i64_array_assertion", I64_ARRAY_ASSERTION, "1");
    run_and_normalize("rd31_i64_array_push", I64_ARRAY_PUSH, "4");
    run_and_normalize(
        "rd31_i64_array_direct_literal",
        I64_ARRAY_DIRECT_LITERAL,
        "2",
    );
}

#[test]
fn an_inferred_integer_array_stays_a_number_array() {
    run_and_normalize(
        "rd31_number_array_annotated_local",
        NUMBER_ARRAY_ANNOTATED_LOCAL,
        "1",
    );
    run_and_normalize(
        "rd31_number_array_annotated_mutation",
        NUMBER_ARRAY_ANNOTATED_MUTATION,
        "2.5",
    );
    run_and_normalize(
        "rd31_number_array_fractional_push",
        NUMBER_ARRAY_FRACTIONAL_PUSH,
        "0.5",
    );
    run_and_normalize(
        "rd31_number_array_unannotated_argument",
        NUMBER_ARRAY_UNANNOTATED_ARGUMENT,
        "1",
    );
}

#[test]
fn a_write_to_a_declare_static_without_storage_is_not_refused() {
    run_and_normalize(
        "rd31_declare_static_plain_write",
        DECLARE_STATIC_PLAIN_WRITE,
        "1",
    );
    run_and_normalize(
        "rd31_declare_static_plain_write_in_function",
        DECLARE_STATIC_PLAIN_WRITE_IN_FUNCTION,
        "7",
    );
}

#[test]
fn a_read_of_a_declare_static_without_storage_stays_refused() {
    assert_refused_with(
        "rd31_declare_static_plain_read",
        DECLARE_STATIC_PLAIN_READ,
        "E0429",
        "111",
    );
}

#[test]
fn a_question_marked_declare_static_reads_undefined() {
    run_and_normalize(
        "rd31_declare_static_question_read",
        DECLARE_STATIC_QUESTION_READ,
        "111",
    );
    run_and_normalize(
        "rd31_declare_static_question_local",
        DECLARE_STATIC_QUESTION_LOCAL,
        "111",
    );
}

#[test]
fn a_question_marked_plain_static_reads_undefined() {
    run_and_normalize("rd31_static_question_read", STATIC_QUESTION_READ, "111");
    run_and_normalize("rd31_static_question_write", STATIC_QUESTION_WRITE, "999");
    run_and_normalize(
        "rd31_static_question_initialized",
        STATIC_QUESTION_INITIALIZED,
        "999",
    );
}

#[test]
fn an_element_assignment_through_a_nested_index_rebinds_the_owner() {
    run_and_normalize(
        "rd31_nested_index_rebind_zero",
        NESTED_INDEX_REBIND_ZERO,
        "1",
    );
    run_and_normalize("rd31_nested_index_rebind_one", NESTED_INDEX_REBIND_ONE, "2");
}

#[test]
fn an_in_place_element_write_of_a_flat_receiver_needs_no_snapshot() {
    run_and_normalize(
        "rd31_nested_index_in_place_write",
        NESTED_INDEX_IN_PLACE_WRITE,
        "99",
    );
}

#[test]
fn an_in_place_element_write_of_a_nested_receiver_together_with_a_rebind_is_refused() {
    assert_refused_with(
        "rd31_nested_index_in_place_write_and_rebind",
        NESTED_INDEX_IN_PLACE_WRITE_AND_REBIND,
        "E0427",
        "99",
    );
}

#[test]
fn an_unrelated_element_write_makes_no_callee_summary_opaque() {
    run_and_normalize_after_module_init(
        "rd31_unrelated_global_element_write",
        UNRELATED_GLOBAL_ELEMENT_WRITE,
        "2",
    );
    run_and_normalize_after_module_init(
        "rd31_unrelated_global_element_write_in_closure",
        UNRELATED_GLOBAL_ELEMENT_WRITE_IN_CLOSURE,
        "2",
    );
}

#[test]
fn a_negated_inferred_local_array_stays_a_number_array() {
    run_and_normalize(
        "rd31_negated_local_fractional_push",
        NEGATED_LOCAL_FRACTIONAL_PUSH,
        "0.5",
    );
    run_and_normalize("rd31_negated_local_value", NEGATED_LOCAL_VALUE, "-3");
    run_and_normalize(
        "rd31_negated_local_i64_context",
        NEGATED_LOCAL_I64_CONTEXT,
        "-3",
    );
}
