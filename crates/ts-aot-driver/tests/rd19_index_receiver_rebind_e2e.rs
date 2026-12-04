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

fn rust_of(source: &str) -> String {
    let out = compile(source);
    assert!(
        !out.has_errors(),
        "must compile through the full pipeline; got {:?}",
        out.diagnostics
    );
    out.rust_source
        .expect("emit-rust must populate rust_source")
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

fn run_and_normalize(package: &str, source: &str, expected: &str) -> String {
    let rust = rust_of(source);
    let main = main_that_prints(package, &rust);
    let stdout = run_generated_crate(package, &rust, &main);
    let printed = stdout.lines().last().unwrap_or_default().trim().to_owned();
    assert_eq!(
        printed, expected,
        "`node --experimental-strip-types` v26.13.1 prints {expected} for this source, so the \
         generated crate must print {expected}; got `{printed}` with stdout:\n{stdout}"
    );
    compact(&rust)
}

fn assert_refused(source: &str) {
    let out = compile(source);
    let codes: Vec<&str> = out
        .diagnostics
        .errors()
        .map(|diagnostic| diagnostic.code.as_str())
        .collect();
    assert!(
        codes.contains(&"E0516"),
        "a call in the index that may reassign the receiver must be refused with E0516; got \
         {codes:?} with diagnostics {:?}",
        out.diagnostics
    );
    assert!(
        out.rust_source.is_none(),
        "a refused index update must not emit Rust; got:\n{:?}",
        out.rust_source
    );
}

const GLOBAL_GROW: &str = "let a: number[] = [1, 2, 3]; \
     function grow(): number { a.push(9); a.push(9); a.push(9); return 0; } \
     export function got(): number { a[grow()] = 5; return a[0] * 10 + a.length; }";

const CAPTURED_GROW: &str = "export function got(): number { \
     let a: number[] = [1, 2, 3]; \
     const grow = (): number => { a.push(9); a.push(9); a.push(9); return 0; }; \
     a[grow()] = 5; return a[0] * 10 + a.length; }";

const GLOBAL_SELF_ASSIGN: &str = "let a: number[] = [1, 2, 3]; \
     function self(): number { a = a; return 0; } \
     export function got(): number { a[self()] = 5; return a[0] * 10 + a.length; }";

const CAPTURED_SELF_ASSIGN: &str = "export function got(): number { \
     let a: number[] = [1, 2, 3]; \
     const self = (): number => { a = a; return 0; }; \
     a[self()] = 5; return a[0] * 10 + a.length; }";

const EMPTY_SWAP: &str = "let a: number[] = []; const b: number[] = []; \
     function swap(): number { a = b; return 0; } \
     export function got(): number { a[swap()] = 5; return a.length * 10 + b.length; }";

const LOCAL_INDEX_CALL: &str = "export function got(): number { \
     let a: number[] = [0, 0, 0]; const f = (): number => 0; \
     a[f()] = 5; return a[0] * 10 + a.length; }";

const GLOBAL_SWAP: &str = "let a: number[] = [0, 0, 0]; const b: number[] = [7, 7, 7]; \
     function swap(): number { a = b; return 0; } \
     export function got(): number { a[swap()] = 5; return a[0] * 10 + b[0]; }";

const CAPTURED_SWAP: &str = "export function got(): number { \
     let a: number[] = [0, 0, 0]; const b: number[] = [7, 7, 7]; \
     const swap = (): number => { a = b; return 0; }; \
     a[swap()] = 5; return a[0] * 10 + b[0]; }";

const CLASS_FIELD_SWAP: &str = "class Box { a: number[] = [0, 0, 0]; \
     b: number[] = [7, 7, 7]; \
     swap(): number { this.a = this.b; return 0; } \
     got(): number { this.a[this.swap()] = 5; return this.a[0] * 10 + this.b[0]; } } \
     export function got(): number { return new Box().got(); }";

const CAPTURED_READ_ONLY_INDEX: &str = "export function got(): number { \
     const a: number[] = [1, 2, 3]; const k = (): number => a[0]; \
     a[k()] = 9; return a[0] * 10 + a[1]; }";

const APPEND_INDEX: &str = "const g: number[] = [1, 2, 3]; \
     export function got(): number { g[g.length] = 5; return g.length * 100 + g[3]; }";

const CALL_RECEIVER: &str = "const g: number[] = [0, 0, 0]; const order: number[] = []; \
     function recv(): number[] { order.push(1); return g; } \
     function idx(): number { order.push(2); return 0; } \
     export function got(): number { recv()[idx()] = 1; return order[0] * 10 + order[1]; }";

const CHAINED_WRITE: &str = "export function got(): number { \
     const a: number[] = [0, 0, 0]; const b: number[] = [0, 0, 0]; \
     const f = (): number => 0; const g = (): number => 1; \
     a[f()] = b[g()] = 1; return a[0] * 100 + a[1] * 10 + b[1]; }";

const CONST_LOCAL_COMPOUND: &str = "export function got(): number { \
     const a: number[] = [1, 2, 3]; const f = (): number => 0; \
     a[f()] += 1; return a[0] * 10 + a.length; }";

const CAPTURED_COMPOUND: &str = "export function got(): number { \
     let a: number[] = [0, 0, 0]; \
     const read = (): number => a[0]; \
     const f = (): number => 0; \
     a[f()] += 1; return a[0] * 10 + read(); }";

const GLOBAL_COMPOUND: &str = "let a: number[] = [1, 2, 3]; \
     function f(): number { return 0; } \
     export function got(): number { a[f()] += 1; return a[0] * 10 + a.length; }";

const CLASS_FIELD_COMPOUND: &str = "class Box { a: number[] = [0, 0, 0]; \
     swap(): number { this.a = [7, 7, 7]; return 0; } \
     got(): number { this.a[this.swap()] += 1; return this.a[0] * 10 + this.a.length; } } \
     export function got(): number { return new Box().got(); }";

const INDIRECT_REBIND: &str = "let a: number[] = [1, 2, 3]; \
     function helper(): void { a = [9, 9, 9]; } \
     function set(): number { helper(); return 0; } \
     export function got(): number { a[set()] = 5; return a[0] * 10 + a.length; }";

const CLOSURE_INDIRECT_REBIND: &str = "export function got(): number { \
     let a: number[] = [0, 0, 0]; const b: number[] = [7, 7, 7]; \
     const set = (): void => { a = b; }; \
     const f = (): number => { set(); return 0; }; \
     a[f()] = 5; return a[0] * 10 + b[0]; }";

const REBINDING_CLOSURE_INDEX: &str = "export function got(): number { \
     let a: number[] = [0, 0, 0]; const b: number[] = [7, 7, 7]; \
     const f = (): number => { a = b; return 0; }; \
     a[f()] = 5; return a[0] * 10 + b[0]; }";

const HOISTED_REBIND: &str = "let a: number[] = [0, 0, 0]; \
     function swap(): number { a = [7, 7, 7]; return 0; } \
     export function got(): number { const i = swap(); a[i] = 5; return a[0] * 10 + a.length; }";

const SEQUENCE_REBIND: &str = "export function got(): number { \
     let a: number[] = [0, 0, 0]; const b: number[] = [7, 7, 7]; \
     a[(a = b, 0)] = 5; return a[0] * 10 + b[0]; }";

const PLANE_ORDERED_INDEX: &str = "const g: number[] = [0, 0, 0]; const order: number[] = []; \
     function recv(): number[] { order.push(1); return g; } \
     function idx(): number { order.push(2); return 0; } \
     export function got(): number { recv()[idx()] = 1; return order[0] * 10 + order[1]; }";

#[test]
fn a_call_that_only_mutates_the_global_array_still_writes_it() {
    run_and_normalize("rd19_global_grow", GLOBAL_GROW, "56");
}

#[test]
fn a_call_that_only_mutates_a_captured_array_still_writes_it() {
    run_and_normalize("rd19_captured_grow", CAPTURED_GROW, "56");
}

#[test]
fn a_self_assignment_in_the_index_does_not_drop_the_global_write() {
    run_and_normalize("rd19_global_self", GLOBAL_SELF_ASSIGN, "53");
}

#[test]
fn a_self_assignment_in_the_index_does_not_drop_a_captured_write() {
    run_and_normalize("rd19_captured_self", CAPTURED_SELF_ASSIGN, "53");
}

#[test]
fn a_swap_between_two_empty_arrays_is_refused_instead_of_writing_the_wrong_array() {
    assert_refused(EMPTY_SWAP);
}

#[test]
fn a_non_captured_local_receiver_with_a_call_index_still_writes() {
    run_and_normalize("rd19_local_index_call", LOCAL_INDEX_CALL, "53");
}

#[test]
fn a_global_receiver_reassigned_by_the_index_is_refused() {
    assert_refused(GLOBAL_SWAP);
}

#[test]
fn a_captured_receiver_reassigned_by_the_index_is_refused() {
    assert_refused(CAPTURED_SWAP);
}

#[test]
fn a_class_field_receiver_reassigned_by_the_index_is_refused() {
    assert_refused(CLASS_FIELD_SWAP);
}

#[test]
fn an_index_that_only_reads_a_captured_array_still_writes_it() {
    run_and_normalize("rd19_captured_read_only", CAPTURED_READ_ONLY_INDEX, "19");
}

#[test]
fn an_append_index_on_a_place_receiver_still_appends() {
    run_and_normalize("rd19_append", APPEND_INDEX, "405");
}

#[test]
fn a_call_receiver_is_still_evaluated_before_the_index() {
    run_and_normalize("rd19_call_receiver", CALL_RECEIVER, "12");
}

#[test]
fn a_chained_index_write_still_matches_node() {
    run_and_normalize("rd19_chained_write", CHAINED_WRITE, "101");
}

#[test]
fn a_const_local_compound_update_with_a_non_capturing_index_still_matches_node() {
    run_and_normalize("rd19_const_local_compound", CONST_LOCAL_COMPOUND, "23");
}

#[test]
fn a_captured_local_compound_update_with_a_non_capturing_index_still_matches_node() {
    run_and_normalize("rd19_captured_compound", CAPTURED_COMPOUND, "11");
}

#[test]
fn a_mutable_global_compound_update_with_a_non_rebinding_index_still_matches_node() {
    run_and_normalize("rd19_global_compound", GLOBAL_COMPOUND, "23");
}

#[test]
fn a_class_field_compound_update_with_a_call_index_is_refused() {
    assert_refused(CLASS_FIELD_COMPOUND);
}

#[test]
fn an_indirect_write_through_the_index_is_refused() {
    assert_refused(INDIRECT_REBIND);
}

#[test]
fn an_indirect_write_through_a_closure_in_the_index_is_refused() {
    assert_refused(CLOSURE_INDIRECT_REBIND);
}

#[test]
fn a_capturing_closure_that_reassigns_the_receiver_is_refused() {
    assert_refused(REBINDING_CLOSURE_INDEX);
}

#[test]
fn a_direct_assignment_inside_the_index_still_writes_the_old_array() {
    run_and_normalize("rd19_sequence_rebind", SEQUENCE_REBIND, "77");
}

#[test]
fn the_suggested_workaround_compiles_and_matches_node() {
    run_and_normalize("rd19_hoisted_rebind", HOISTED_REBIND, "53");
}

#[test]
fn the_emitted_rust_no_longer_compares_allocation_pointers() {
    let norm = compact(&rust_of(GLOBAL_GROW));
    assert!(
        !norm.contains("__ts_receiver_id") && !norm.contains("as_ptr"),
        "the write must not be guarded by a runtime allocation-pointer comparison; got:\n{norm}"
    );
    assert!(
        norm.contains("__ts_aot_array_set"),
        "the plain write must call the runtime setter directly; got:\n{norm}"
    );
}

#[test]
fn the_call_receiver_keeps_its_own_evaluation_order() {
    let norm = compact(&rust_of(PLANE_ORDERED_INDEX));
    let receiver_at = norm
        .find("letmut__ts_receiver=recv(")
        .expect("a call receiver must be bound before the index runs; got:\n{norm}");
    let index_at = norm
        .find("let__ts_index=")
        .expect("the index expression must still be evaluated; got:\n{norm}");
    assert!(
        receiver_at < index_at,
        "JavaScript evaluates `recv()[idx()]` as receiver, then index; got:\n{norm}"
    );
}

#[test]
fn a_fractional_index_write_is_still_refused_at_runtime() {
    let source = "const g: number[] = [100, 200, 300]; \
         export function got(): number { const k: number = 1.5; g[k] = 9; return g.length; }";
    let rust = rust_of(source);
    let main = main_that_prints("rd19_fractional_write", &rust);
    let output =
        ts_aot_test_support::run_generated_crate_output("rd19_fractional_write", &rust, &main);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success(),
        "a fractional array index write must abort instead of writing the wrong slot; stderr:\n{stderr}"
    );
    assert!(
        stderr.contains("is not a valid array index"),
        "the runtime refusal must name the invalid index; stderr:\n{stderr}"
    );
}
