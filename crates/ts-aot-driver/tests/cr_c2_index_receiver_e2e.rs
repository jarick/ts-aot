use ts_aot_driver::{CompileOptions, Driver, EmitStage};
use ts_aot_test_support::run_generated_crate;

fn compile_with(source: &str, emit: EmitStage) -> ts_aot_driver::DriverOutput {
    Driver::new().compile_source("test.ts", source, &CompileOptions { emit, module: true })
}

fn rust_of(source: &str) -> String {
    let out = compile_with(source, EmitStage::Rust);
    assert!(
        !out.has_errors(),
        "must compile through the full pipeline; got {:?}",
        out.diagnostics
    );
    out.rust_source
        .expect("emit-rust must populate rust_source")
}

fn mir_of(source: &str) -> String {
    let out = compile_with(source, EmitStage::Mir);
    assert!(
        !out.has_errors(),
        "must compile through the full pipeline; got {:?}",
        out.diagnostics
    );
    out.artifact(EmitStage::Mir)
        .expect("emit-mir must populate the mir artifact")
        .to_owned()
}

fn compact(rust: &str) -> String {
    rust.chars().filter(|c| !c.is_whitespace()).collect()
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
         {package}::__ts_aot_dispatch_ts_aot_tla_main(&ctx, &[]);\n    \
         println!(\"{{}}\", {package}::got(&ctx));\n}}\n"
    )
}

fn main_that_prints_without_tla(package: &str) -> String {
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

fn run_and_normalize_with(package: &str, source: &str, expected: &str, main: &str) -> String {
    let rust = rust_of(source);
    let stdout = run_generated_crate(package, &rust, main);
    let printed = stdout.lines().last().unwrap_or_default().trim().to_owned();
    assert_eq!(
        printed, expected,
        "`node --experimental-strip-types` v26.13.1 prints {expected} for this source, so the \
         generated crate must print {expected}; got `{printed}` with stdout:\n{stdout}"
    );
    compact(&rust)
}

fn run_and_normalize(package: &str, source: &str, expected: &str) -> String {
    run_and_normalize_with(package, source, expected, &main_that_prints(package))
}

const GLOBAL_REBINDING_INDEX: &str = "let a: number[] = [1, 2, 3]; let b: number[] = [9]; \
     export function got(): number { return a[(a = b, 0)] ?? -1; }";

const LOCAL_REBINDING_INDEX: &str = "export function got(): number { \
     let a: number[] = [1, 2, 3]; const b: number[] = [9]; return a[(a = b, 0)] ?? -1; }";

const GLOBAL_PLAIN_REBINDING_INDEX: &str = "let a: number[] = [1, 2, 3]; let b: number[] = [9]; \
     export function got(): number { return a[(a = b, 0)]; }";

const GLOBAL_OPTIONAL_CHAIN_REBINDING_INDEX: &str = "class K { x: number; constructor(x: number) { this.x = x; } } \
     let a: (K | undefined)[] = [new K(1)]; let b: (K | undefined)[] = [new K(9)]; \
     export function got(): number { return a[(a = b, 0)]?.x ?? -1; }";

const GLOBAL_NESTED_REBINDING_INDEX: &str = "let a: number[] = [5, 2, 3]; \
     let b: number[] = [9, 8, 7, 6, 5, 4]; \
     export function got(): number { return b[a[(a = b, 0)]]; }";

const GLOBAL_INDEX_REBINDS_THROUGH_A_CALL: &str = "class K { x: number; constructor(x: number) { this.x = x; } } \
     let a: (K | undefined)[] = [new K(1)]; let b: (K | undefined)[] = [new K(9)]; \
     function rebind(): number { a = b; return 0; } \
     export function got(): number { return a[rebind()]?.x ?? -1; }";

const GLOBAL_INDEX_CLEARS_AN_ELEMENT: &str = "class K { x: number; constructor(x: number) { this.x = x; } } \
     let a: (K | undefined)[] = [new K(1)]; \
     function pick(): number { a[0] = undefined; return 0; } \
     export function got(): number { return a[pick()]?.x ?? -1; }";

const OUT_OF_RANGE_PLAIN_READ: &str = "const g: number[] = [1, 2, 3]; \
     export function got(): number { return g[7] ?? -1; }";

const OUT_OF_RANGE_OPTIONAL_ELEMENT_READ: &str = "const g: (number | undefined)[] = [1, 2, 3]; \
     export function got(): number { return g[7] ?? -1; }";

const IN_RANGE_PLAIN_READ: &str = "const g: number[] = [1, 2, 3]; \
     export function got(): number { return g[1] ?? -1; }";

const OUT_OF_RANGE_OPTIONAL_ELEMENT_NARROWED_READ: &str = "const g: (number | undefined)[] = [1, 2, 3]; \
     export function got(): number { const v = g[7]; if (v === undefined) { return -1; } return v; }";

#[test]
fn a_global_rebinding_index_reads_the_receiver_before_the_index() {
    let mir = mir_of(GLOBAL_REBINDING_INDEX);
    let snapshot = mir
        .find("= a\n")
        .expect("the receiver of the index read must be snapshotted into a local");
    let rebind = mir
        .find("assign a =")
        .expect("the rebinding index must still be evaluated");
    assert!(
        snapshot < rebind,
        "`a[(a = b, 0)]` evaluates the receiver before the index, so the snapshot must precede \
         the rebind; got:\n{mir}"
    );
    run_and_normalize("cr_c2_global_rebind", GLOBAL_REBINDING_INDEX, "1");
}

#[test]
fn a_local_rebinding_index_reads_the_receiver_before_the_index() {
    let mir = mir_of(LOCAL_REBINDING_INDEX);
    let snapshot = mir
        .find("= local(0)\n")
        .expect("the local receiver of the index read must be snapshotted into a local");
    let rebind = mir
        .find("assign local(0) =")
        .expect("the rebinding index must still be evaluated");
    assert!(
        snapshot < rebind,
        "`a[(a = b, 0)]` over a local evaluates the receiver before the index, so the snapshot \
         must precede the rebind; got:\n{mir}"
    );
    run_and_normalize_with(
        "cr_c2_local_rebind",
        LOCAL_REBINDING_INDEX,
        "1",
        &main_that_prints_without_tla("cr_c2_local_rebind"),
    );
}

#[test]
fn a_plain_index_read_keeps_the_receiver_the_binding_held_before_the_index() {
    run_and_normalize("cr_c2_plain_rebind", GLOBAL_PLAIN_REBINDING_INDEX, "1");
}

#[test]
fn an_optional_chain_index_read_keeps_the_receiver_the_binding_held_before_the_index() {
    run_and_normalize(
        "cr_c2_chain_rebind",
        GLOBAL_OPTIONAL_CHAIN_REBINDING_INDEX,
        "1",
    );
}

#[test]
fn a_nested_index_read_keeps_the_inner_receiver_the_binding_held_before_the_index() {
    run_and_normalize("cr_c2_nested_rebind", GLOBAL_NESTED_REBINDING_INDEX, "4");
}

#[test]
fn an_index_that_rebinds_the_global_through_a_call_still_reads_the_original_receiver() {
    run_and_normalize(
        "cr_c2_call_rebind",
        GLOBAL_INDEX_REBINDS_THROUGH_A_CALL,
        "1",
    );
}

#[test]
fn an_index_that_only_clears_an_element_still_observes_the_clear() {
    let norm = run_and_normalize("cr_c2_call_clear", GLOBAL_INDEX_CLEARS_AN_ELEMENT, "-1");
    assert!(
        !norm.contains("from_iter_in"),
        "the index only writes an element of `a`, so the read must observe the element it cleared \
         and must not work on a stale copy; got:\n{norm}"
    );
}

#[test]
fn an_out_of_range_read_of_a_number_array_yields_undefined_for_the_coalesce() {
    let norm = run_and_normalize("cr_c2_out_of_range_plain", OUT_OF_RANGE_PLAIN_READ, "-1");
    assert!(
        norm.contains("__ts_aot_array_get::<f64>("),
        "an index read whose result flows into `??` must be bounds-checked, so an out-of-range \
         index yields `None` instead of panicking; got:\n{norm}"
    );
}

#[test]
fn an_out_of_range_read_of_an_optional_element_array_yields_undefined_for_the_coalesce() {
    run_and_normalize(
        "cr_c2_out_of_range_optional",
        OUT_OF_RANGE_OPTIONAL_ELEMENT_READ,
        "-1",
    );
}

#[test]
fn an_out_of_range_read_of_an_optional_element_array_narrows_to_undefined() {
    let norm = run_and_normalize(
        "cr_c2_out_of_range_optional_narrowed",
        OUT_OF_RANGE_OPTIONAL_ELEMENT_NARROWED_READ,
        "-1",
    );
    assert!(
        norm.contains("__ts_aot_array_get_or_default::<Option<f64>>("),
        "an index read whose declared type is optional must be bounds-checked, so an out-of-range \
         index yields `None`; got:\n{norm}"
    );
}

#[test]
fn an_in_range_read_of_a_number_array_still_yields_its_element() {
    let norm = run_and_normalize("cr_c2_in_range_plain", IN_RANGE_PLAIN_READ, "2");
    assert!(
        norm.contains("__ts_aot_array_get::<f64>("),
        "the bounds-checked read must stay in place for an in-range index; got:\n{norm}"
    );
}
