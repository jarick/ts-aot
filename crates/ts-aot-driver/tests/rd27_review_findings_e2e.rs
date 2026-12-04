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

fn node_prints(label: &str, source: &str) -> String {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_rd27_review_{}_{}_{}",
        std::process::id(),
        label,
        counter
    ));
    std::fs::create_dir_all(&dir).expect("create the node fixture directory");
    let _directory = NodeFixtureDirectory(dir.clone());
    let file = dir.join("fixture.ts");
    std::fs::write(&file, format!("{source}\nconsole.log(String(got()));\n"))
        .expect("write the node fixture");
    let output = std::process::Command::new("node")
        .arg("--experimental-strip-types")
        .arg(&file)
        .output()
        .expect("run node --experimental-strip-types");
    assert!(
        output.status.success(),
        "{label}: node --experimental-strip-types must run the fixture;\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn run_and_normalize(label: &str, source: &str, expected: &str) {
    assert_eq!(
        node_prints(label, source),
        expected,
        "{label}: `node --experimental-strip-types` v26.13.1 prints {expected} for this source"
    );
    let rust = rust_of(source);
    let main = main_that_prints(label);
    let stdout = run_generated_crate(label, &rust, &main);
    let printed = stdout.lines().last().unwrap_or_default().trim().to_owned();
    assert_eq!(
        printed, expected,
        "{label}: the generated crate must print {expected}; got `{printed}` with stdout:\n{stdout}"
    );
}

const CAPTURED_OPTIONAL_ARRAY_READ: &str = "export function got(): number { \
     let a: i64[] | undefined = [1, 2, 3]; \
     const read = (): number => a[0] ?? -1; return read() + 1; }";

const CAPTURED_OPTIONAL_ARRAY_ABSENT: &str = "export function got(): number { \
     let a: i64[] | undefined = undefined; \
     const read = (): number => { try { return a[0] ?? -1; } catch { return 42; } }; \
     return read(); }";

const PLAIN_OPTIONAL_ARRAY_KEY_RUNS: &str = "let n = 0; \
     function bump(): number { n = n + 1; return 0; } \
     export function got(): number { const a: i64[] | undefined = undefined; \
     try { return a[bump()] ?? -1; } catch { return n; } }";

const CAPTURED_OPTIONAL_ARRAY_KEY_RUNS: &str = "let n = 0; \
     function bump(): number { n = n + 1; return 0; } \
     export function got(): number { let a: i64[] | undefined = undefined; \
     const read = (): number => { try { return a[bump()] ?? -1; } catch { return n; } }; \
     return read(); }";

const GENERATOR_PARAMETER_NAMED_LIKE_A_FIELD: &str = "class Counter { items: number = 7; } \
     export function* values(items: number[], p: Counter): Generator<number> { yield p.items; } \
     export function got(): number { let s = 0; \
     for (const v of values([1], new Counter())) { s = s + v; } return s; }";

const GENERATOR_PARAMETER_NAMED_LIKE_A_STRUCT_LITERAL_FIELD: &str = "class Counter { count: number = 1; } \
     export function* values(count: string): Generator<number> { \
     const c = new Counter(); yield c.count; } \
     export function got(): number { let s = 0; \
     for (const v of values(\"x\")) { s = s + v; } return s; }";

const ARRAY_IN_FINDS_PROTOTYPE_MEMBERS: &str = "export function got(): number { \
     const a: number[] = [1, 2, 3]; \
     return (\"push\" in a ? 1 : 0) + (\"length\" in a ? 10 : 0) + (\"0\" in a ? 100 : 0) \
     + (\"9\" in a ? 1000 : 0) + (\"nope\" in a ? 10000 : 0); }";

const CONTINUE_CANCELLED_BY_A_THROW: &str = "export function got(): number { let i = 0; \
     while (i < 2) { i++; try { break; } finally { \
     try { try { continue; } finally { throw 1; } } catch { } } } return i; }";

const CONTINUE_CANCELS_A_PENDING_BREAK: &str = "export function got(): number { let i = 0; \
     while (i < 3) { i++; try { break; } finally { if (i < 2) { continue; } } } return i; }";

const INDEX_KEY_CALL_REPLACES_THE_RECEIVER: &str = "class Box { items: number[] = [1, 2, 3]; } \
     function reset(b: Box): number { b.items = [7, 8, 9]; return 0; } \
     export function got(): number { const box = new Box(); \
     return box.items[(reset(box), 0)] ?? -1; }";

const INDEX_KEY_MUTATES_THE_RECEIVER_IN_PLACE: &str = "export function got(): number { \
     const rows: number[][] = [[7]]; return rows[0][(rows[0][0] = 9, 0)]; }";

const NEW_ARRAY_ZERO_AND_ELEMENTS: &str = "export function got(): number { \
     const a: number[] = new Array(0); const b = new Array(1, 2, 3); \
     return a.length * 100 + b[1] * 10 + b.length; }";

const CLOSURE_OVERWRITES_ITS_ALIAS_SOURCE: &str = "export function got(): number { \
     const source: number[] = [1, 2, 3]; const replacement: number[] = [9]; \
     let alias: number[] = replacement; \
     const reassign = (): void => { alias = source; alias = replacement; }; \
     class K { m(): number { return source[0]; } } \
     const k = new K(); reassign(); alias[0] = 5; return k.m(); }";

#[test]
fn a_captured_optional_array_read_by_index_compiles_and_reads() {
    run_and_normalize("rd27_opt_shared_read", CAPTURED_OPTIONAL_ARRAY_READ, "2");
}

#[test]
fn a_captured_absent_optional_array_read_throws_a_type_error() {
    run_and_normalize(
        "rd27_opt_shared_absent",
        CAPTURED_OPTIONAL_ARRAY_ABSENT,
        "42",
    );
}

#[test]
fn a_plain_index_key_runs_before_the_absent_base_throws() {
    run_and_normalize("rd27_opt_key_plain", PLAIN_OPTIONAL_ARRAY_KEY_RUNS, "1");
}

#[test]
fn a_captured_index_key_runs_before_the_absent_base_throws() {
    run_and_normalize(
        "rd27_opt_key_captured",
        CAPTURED_OPTIONAL_ARRAY_KEY_RUNS,
        "1",
    );
}

#[test]
fn a_generator_parameter_named_like_a_yielded_field_is_not_refused() {
    run_and_normalize(
        "rd27_gen_field_param",
        GENERATOR_PARAMETER_NAMED_LIKE_A_FIELD,
        "7",
    );
}

#[test]
fn a_generator_parameter_named_like_a_struct_literal_field_is_not_refused() {
    run_and_normalize(
        "rd27_gen_struct_field_param",
        GENERATOR_PARAMETER_NAMED_LIKE_A_STRUCT_LITERAL_FIELD,
        "1",
    );
}

#[test]
fn the_in_operator_finds_inherited_array_members() {
    run_and_normalize("rd27_array_in", ARRAY_IN_FINDS_PROTOTYPE_MEMBERS, "111");
}

#[test]
fn a_continue_cancelled_by_a_throw_keeps_the_pending_break() {
    run_and_normalize(
        "rd27_continue_cancelled",
        CONTINUE_CANCELLED_BY_A_THROW,
        "1",
    );
}

#[test]
fn a_continue_that_completes_its_finally_overrides_the_pending_break() {
    run_and_normalize(
        "rd27_continue_overrides_break",
        CONTINUE_CANCELS_A_PENDING_BREAK,
        "2",
    );
}

#[test]
fn an_index_key_call_that_replaces_the_receiver_reads_the_old_array() {
    run_and_normalize(
        "rd27_index_key_call",
        INDEX_KEY_CALL_REPLACES_THE_RECEIVER,
        "1",
    );
}

#[test]
fn an_index_key_that_mutates_the_receiver_element_reads_the_new_value() {
    run_and_normalize(
        "rd27_index_key_element",
        INDEX_KEY_MUTATES_THE_RECEIVER_IN_PLACE,
        "9",
    );
}

#[test]
fn new_array_with_zero_and_with_elements_builds_the_expected_arrays() {
    run_and_normalize("rd27_new_array", NEW_ARRAY_ZERO_AND_ELEMENTS, "23");
}

#[test]
fn a_straight_line_closure_overwrite_drops_the_replaced_source() {
    run_and_normalize(
        "rd27_closure_overwrite",
        CLOSURE_OVERWRITES_ITS_ALIAS_SOURCE,
        "1",
    );
}

#[test]
fn a_replaced_receiver_source_in_a_branch_is_still_refused() {
    const SOURCE: &str = "export function got(): number { \
         const source: number[] = [1, 2, 3]; const replacement: number[] = [9]; \
         let alias: number[] = replacement; \
         const reassign = (c: boolean): void => { \
         if (c) { alias = source; } else { alias = replacement; } }; \
         class K { m(): number { return source[0]; } } \
         const k = new K(); reassign(true); alias[0] = 5; return k.m(); }";
    let out = compile(SOURCE);
    let codes: Vec<&str> = out
        .diagnostics
        .errors()
        .map(|diagnostic| diagnostic.code.as_str())
        .collect();
    assert!(
        codes.contains(&"E0419"),
        "a branch join must keep every source that can reach the target, so the captured array is \
         still refused; got {codes:?} with diagnostics {:?}",
        out.diagnostics
    );
}
