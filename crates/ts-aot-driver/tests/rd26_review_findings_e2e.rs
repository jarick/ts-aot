use std::sync::atomic::{AtomicU64, Ordering};

use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};
use ts_aot_test_support::run_generated_crate;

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

fn rust_of(source: &str) -> String {
    let out = compile(source);
    assert!(
        !out.has_errors(),
        "the source must compile through the full pipeline; got {:?}",
        out.diagnostics
    );
    out.rust_source.expect("an accepted source must emit Rust")
}

fn compact(rust: &str) -> String {
    rust.chars().filter(|c| !c.is_whitespace()).collect()
}

fn main_that_prints(package: &str, rust: &str) -> String {
    let tla = if rust.contains("__ts_aot_dispatch_ts_aot_tla_main") {
        format!("{package}::__ts_aot_dispatch_ts_aot_tla_main(&ctx, &[]);")
    } else {
        String::new()
    };
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\n\
         struct NoHost;\n\
         impl Host for NoHost {{}}\n\n\
         fn main() {{\n    \
         let host = NoHost;\n    \
         let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    \
         {tla}\n    \
         println!(\"{{}}\", {package}::got(&ctx));\n}}\n"
    )
}

fn node_prints(label: &str, source: &str) -> String {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_rd26_findings_{}_{}_{}",
        std::process::id(),
        label,
        counter
    ));
    std::fs::create_dir_all(&dir).expect("create the node fixture directory");
    let file = dir.join("fixture.ts");
    std::fs::write(&file, format!("{source}\nconsole.log(String(got()));\n"))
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

fn assert_matches_node(label: &str, source: &str, expected: &str) -> String {
    assert_eq!(
        node_prints(label, source),
        expected,
        "{label}: `node --experimental-strip-types` v26.13.1 prints {expected} for this source"
    );
    let rust = rust_of(source);
    let stdout = run_generated_crate(label, &rust, &main_that_prints(label, &rust));
    let printed = stdout.lines().last().unwrap_or_default().trim().to_owned();
    assert_eq!(
        printed, expected,
        "{label}: the generated crate must print {expected} instead of `{printed}`; stdout:\n{stdout}"
    );
    rust
}

fn assert_refused_with(label: &str, source: &str, expected_code: &str, node_value: &str) {
    assert_eq!(
        node_prints(label, source),
        node_value,
        "{label}: `node --experimental-strip-types` v26.13.1 prints {node_value} for this source, \
         which the target cannot reproduce, so the source must be refused"
    );
    let out = compile(source);
    let codes: Vec<&str> = out
        .diagnostics
        .errors()
        .map(|diagnostic| diagnostic.code.as_str())
        .collect();
    assert!(
        codes.contains(&expected_code),
        "{label}: the source must be refused with {expected_code}; got {codes:?} with diagnostics {:?}",
        out.diagnostics
    );
    assert!(
        out.rust_source.is_none(),
        "{label}: a refused source must not emit Rust; got:\n{:?}",
        out.rust_source
    );
}

const GLOBAL_INDEX_COMPOUND: &str = "let a: number[] = [10, 20]; \
     let i: number = 0; \
     function f(): number { i = 1; return 1; } \
     export function got(): number { a[i] += f(); return a[0] * 100 + a[1]; }";

const OUT_OF_RANGE_NEGATED_FALLBACK: &str =
    "export function pick(v: i8 | undefined): i8 { return v ?? -129; }";

const IN_RANGE_NEGATED_FALLBACK: &str =
    "export function pick(v: i8 | undefined): i8 { return v ?? -128; }";

const LENGTH_COMPOUND_REBIND: &str = "let a: number[] = [1, 2, 3]; \
     export function got(): number { a.length -= (a = [7, 8], 2); return a.length * 10 + a[0]; }";

const LENGTH_ASSIGNMENT_REBIND: &str = "let a: number[] = [1, 2, 3]; \
     export function got(): number { a.length = (a = [7, 8], 1); return a.length; }";

const LENGTH_PLAIN_UPDATE: &str = "let a: number[] = [1, 2, 3]; \
     export function got(): number { a.length -= 1; return a.length * 10 + a[0]; }";

const OVERRIDE_ORDER: &str = "const order: number[] = []; \
     function mark(n: number): number { order.push(n); return n; } \
     class Base { x: number = mark(1); y: number = mark(2); } \
     class Derived extends Base { x: number = mark(3); } \
     export function got(): number { const d = new Derived(); \
       return order[0] * 100 + order[1] * 10 + order[2]; }";

const DERIVED_RESET: &str = "class Base { x: number | undefined = 7; } \
     class Derived extends Base { x: number | undefined; } \
     export function got(): number { const d = new Derived(); \
       return (d.x === undefined) ? 111 : 999; }";

const RECURSIVE_FIELD_WRITE: &str = "class Node { items: number[] = []; \
       next: Node = new Node(); \
       m(): void { this.items = [1]; this.next.m(); } } \
     export function got(): number { return 7; }";

const GLOBAL_ROOT_REPLACED: &str = "class Box { items: number[] = [0, 0, 0]; } \
     let box: Box = new Box(); \
     function replaceBox(): number { box = new Box(); return 0; } \
     export function got(): number { box.items[0] = replaceBox(); return box.items[0]; }";

const ALIASED_FIELD_WRITE: &str = "class Inner { items: number[] = [1, 2, 3]; \
       reset(): number { this.items = [7, 8, 9]; return 0; } } \
     class Holder { left: Inner; right: Inner; \
       constructor() { this.left = new Inner(); this.right = this.left; } } \
     export function got(): number { const holder: Holder = new Holder(); \
       holder.left.items[holder.right.reset()] = 5; \
       return holder.left.items[0]; }";

const GETTER_EFFECT_SUMMARY: &str = "let a: number[] = [1, 2, 3]; \
     class Box { get index(): number { a = [9, 9, 9]; return 0; } } \
     function key(box: Box): number { return box.index; } \
     export function got(): number { const box = new Box(); a[key(box)] = 5; return a[0]; }";

const CONDITIONAL_CALLABLE: &str = "let a: number[] = [0, 0, 0]; \
     function rebind(): number { a = [7, 7, 7]; return 0; } \
     function decide(flag: boolean): number { \
       let f: () => number = (): number => 7; \
       const rebinder: () => number = (): number => { rebind(); return 0; }; \
       const pure: () => number = (): number => 0; \
       f = flag ? rebinder : pure; \
       a[f()] = 5; \
       return a[0]; } \
     export function got(): number { return decide(true); }";

const INDEXED_RECEIVER_SNAPSHOT: &str = "export function got(): number { \
       const rows: number[][] = [[7]]; return rows[0][(rows[0] = [42], 0)]; }";

const CALL_OWNER_ORDER: &str = "const order: number[] = []; \
     function makeArray(): number[] { order.push(1); return [9, 8]; } \
     function tick(): number { order.push(2); return 0; } \
     export function got(): number { return makeArray()[(tick(), 0)] * 100 \
       + order[0] * 10 + order[1]; }";

#[test]
fn a_global_index_is_captured_before_the_compound_rhs_runs() {
    assert_matches_node("rd26_global_index", GLOBAL_INDEX_COMPOUND, "1120");
}

#[test]
fn an_out_of_range_negated_coalesce_fallback_is_refused() {
    let out = compile(OUT_OF_RANGE_NEGATED_FALLBACK);
    let codes: Vec<&str> = out
        .diagnostics
        .errors()
        .map(|diagnostic| diagnostic.code.as_str())
        .collect();
    assert!(
        codes.contains(&"P0021"),
        "`v ?? -129` must be refused for an `i8` left operand exactly like the bare `129`; got \
         {codes:?} with diagnostics {:?}",
        out.diagnostics
    );
}

#[test]
fn an_in_range_negated_coalesce_fallback_is_accepted() {
    let out = compile(IN_RANGE_NEGATED_FALLBACK);
    assert!(
        !out.has_errors(),
        "`v ?? -128` fits an `i8`, so the diagnostic must not fire; got {:?}",
        out.diagnostics
    );
}

#[test]
fn a_length_compound_update_whose_rhs_rebinds_the_receiver_is_refused() {
    assert_refused_with(
        "rd26_length_compound",
        LENGTH_COMPOUND_REBIND,
        "E0516",
        "27",
    );
}

#[test]
fn a_length_assignment_whose_rhs_rebinds_the_receiver_is_refused() {
    assert_refused_with(
        "rd26_length_assignment",
        LENGTH_ASSIGNMENT_REBIND,
        "E0516",
        "2",
    );
}

#[test]
fn a_length_update_without_a_rebinding_rhs_still_matches_node() {
    assert_matches_node("rd26_length_plain", LENGTH_PLAIN_UPDATE, "21");
}

#[test]
fn a_derived_field_initializer_runs_after_every_base_initializer() {
    let rust = assert_matches_node("rd26_override_order", OVERRIDE_ORDER, "123");
    let norm = compact(&rust);
    assert_eq!(
        norm.matches("x:::std::rc::Rc::new").count(),
        1,
        "an overridden field must be emitted exactly once in the struct literal, with the derived \
         initializer's value; got:\n{norm}"
    );
}

#[test]
fn an_uninitialized_derived_field_resets_the_inherited_initializer() {
    assert_matches_node("rd26_derived_reset", DERIVED_RESET, "111");
}

#[test]
fn a_recursive_field_write_summary_terminates() {
    assert_matches_node("rd26_recursive_summary", RECURSIVE_FIELD_WRITE, "7");
}

#[test]
fn a_global_root_replaced_by_the_right_hand_side_is_refused() {
    assert_refused_with("rd26_global_root", GLOBAL_ROOT_REPLACED, "E0516", "0");
}

#[test]
fn a_field_write_through_a_second_alias_is_refused() {
    assert_refused_with("rd26_alias", ALIASED_FIELD_WRITE, "E0516", "7");
}

#[test]
fn a_getter_effect_inside_a_named_function_summary_is_refused() {
    assert_refused_with("rd26_getter", GETTER_EFFECT_SUMMARY, "E0516", "9");
}

#[test]
fn a_conditional_assignment_of_a_callable_is_refused() {
    assert_refused_with(
        "rd26_conditional_callable",
        CONDITIONAL_CALLABLE,
        "E0516",
        "7",
    );
}

#[test]
fn an_indexed_receiver_is_snapshotted_before_the_key_rebinds_it() {
    assert_matches_node("rd26_indexed_receiver", INDEXED_RECEIVER_SNAPSHOT, "7");
}

#[test]
fn a_call_valued_index_owner_is_evaluated_before_the_key() {
    assert_matches_node("rd26_call_owner", CALL_OWNER_ORDER, "912");
}
