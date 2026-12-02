use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};
use ts_aot_test_support::{run_generated_crate, run_generated_crate_output};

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

fn run_throws(package: &str, source: &str, needle: &str) {
    let rust = rust_of(source);
    let main = main_that_prints(package, &rust);
    let output = run_generated_crate_output(package, &rust, &main);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success(),
        "the generated crate must abort instead of reading or writing the wrong slot; stderr:\n{stderr}"
    );
    assert!(
        stderr.contains(needle),
        "the generated crate must report {needle:?}; stderr:\n{stderr}"
    );
}

const CALL_RECEIVER_BEFORE_INDEX: &str = "const g: number[] = [0, 0, 0]; \
     const order: number[] = []; \
     function recv(): number[] { order.push(1); return g; } \
     function idx(): number { order.push(2); return 0; } \
     export function got(): number { recv()[idx()] = 1; return order[0] * 10 + order[1]; }";

const CLASS_FIELD_RECEIVER_BEFORE_INDEX: &str = "class Box { a: number[] = [0, 0, 0]; \
     order: number[] = []; \
     recv(): Box { this.order.push(1); return this; } \
     idx(): number { this.order.push(2); return 0; } } \
     export function got(): number { const box: Box = new Box(); box.recv().a[box.idx()] = 1; \
     return box.order[0] * 10 + box.order[1]; }";

const COMPOUND_UPDATE_RECEIVER_BEFORE_INDEX: &str = "const g: number[] = [0, 0, 0]; \
     const order: number[] = []; \
     function recv(): number[] { order.push(1); return g; } \
     function idx(): number { order.push(2); return 0; } \
     export function got(): number { recv()[idx()] += 1; return order[0] * 10 + order[1]; }";

const POSTFIX_RECEIVER_BEFORE_INDEX: &str = "const g: number[] = [0, 0, 0]; \
     const order: number[] = []; \
     function recv(): number[] { order.push(1); return g; } \
     function idx(): number { order.push(2); return 0; } \
     export function got(): number { recv()[idx()]++; return order[0] * 10 + order[1]; }";

const OPTIONAL_CHAIN_RECEIVER_BEFORE_INDEX: &str = "export function got(): number { \
     const order: number[] = []; const m: number[][] = [[0, 0, 0]]; \
     const recv = (): number[][] | undefined => { order.push(1); return m; }; \
     const idx = (): number => { order.push(2); return 0; }; \
     (recv()?.[0])![idx()] = 1; return order[0] * 10 + order[1]; }";

const APPEND_INDEX_AFTER_A_CALL_RECEIVER: &str = "const g: number[] = [0, 0, 0]; \
     const order: number[] = []; \
     function recv(): number[] { order.push(1); return g; } \
     function idx(): number { order.push(2); return g.length; } \
     export function got(): number { recv()[idx()] = 5; return order[0] * 10 + order[1]; }";

const APPEND_ON_A_PLACE_RECEIVER: &str = "const g: number[] = [1, 2, 3]; \
     export function got(): number { g[g.length] = 5; return g.length * 100 + g[3]; }";

const FRACTIONAL_COALESCE: &str = "const g: number[] = [100, 200, 300]; \
     export function got(): number { const k: number = 1.5; return g[k] ?? -1; }";

const FRACTIONAL_COALESCE_OPTIONAL_ELEMENT: &str = "const g: (number | undefined)[] = [100, 200, 300]; \
     export function got(): number { const k: number = 1.5; return g[k] ?? -1; }";

const FRACTIONAL_OPTIONAL_CHAIN: &str = "function mkA(): number[] { const a: number[] = [100, 200, 300]; return a; } \
     export function at(a: number[] | undefined, k: number): number { return a?.[k] ?? -1; } \
     export function got(): number { return at(mkA(), 1.5); }";

const INTEGRAL_COALESCE: &str = "const g: number[] = [100, 200, 300]; \
     export function got(): number { const k: number = 1; return g[k] ?? -1; }";

const INTEGRAL_PLAIN_READ: &str = "const g: number[] = [100, 200, 300]; \
     export function got(): number { const k: number = 2; const v: number = g[k] + 1; return v; }";

const FRACTIONAL_WRITE: &str = "const g: number[] = [100, 200, 300]; \
     export function got(): number { const k: number = 1.5; g[k] = 9; return g.length; }";

#[test]
fn a_call_receiver_is_evaluated_before_the_index_of_an_array_write() {
    let norm = run_and_normalize("rd15_call_receiver", CALL_RECEIVER_BEFORE_INDEX, "12");
    let receiver_at = norm
        .find("letmut__ts_receiver=recv(__ctx);")
        .expect("a call receiver must be bound before the index runs; got:\n{norm}");
    let index_at = norm
        .find("let__ts_index=")
        .expect("the index expression must still be evaluated; got:\n{norm}");
    assert!(
        receiver_at < index_at,
        "JavaScript evaluates `recv()[idx()]` as receiver, then index, then the assigned value; \
         got:\n{norm}"
    );
}

#[test]
fn a_class_field_receiver_is_evaluated_before_the_index_of_an_array_write() {
    run_and_normalize(
        "rd15_class_field_receiver",
        CLASS_FIELD_RECEIVER_BEFORE_INDEX,
        "12",
    );
}

#[test]
fn a_compound_update_receiver_is_evaluated_before_the_index() {
    run_and_normalize(
        "rd15_compound_receiver",
        COMPOUND_UPDATE_RECEIVER_BEFORE_INDEX,
        "12",
    );
}

#[test]
fn a_postfix_increment_receiver_is_evaluated_before_the_index() {
    run_and_normalize("rd15_postfix_receiver", POSTFIX_RECEIVER_BEFORE_INDEX, "12");
}

#[test]
fn an_optional_chain_computed_receiver_is_evaluated_before_the_index() {
    run_and_normalize(
        "rd15_optional_chain_receiver",
        OPTIONAL_CHAIN_RECEIVER_BEFORE_INDEX,
        "12",
    );
}

#[test]
fn an_append_index_that_grows_the_array_still_reads_the_receiver_first() {
    run_and_normalize(
        "rd15_append_receiver",
        APPEND_INDEX_AFTER_A_CALL_RECEIVER,
        "12",
    );
}

#[test]
fn an_append_index_on_a_place_receiver_still_appends() {
    run_and_normalize("rd15_append_place", APPEND_ON_A_PLACE_RECEIVER, "405");
}

#[test]
fn a_fractional_index_in_a_coalesce_reads_absent_like_node() {
    run_and_normalize("rd15_fractional_coalesce", FRACTIONAL_COALESCE, "-1");
}

#[test]
fn a_fractional_index_in_a_coalesce_over_an_optional_element_reads_absent_like_node() {
    run_and_normalize(
        "rd15_fractional_coalesce_optional",
        FRACTIONAL_COALESCE_OPTIONAL_ELEMENT,
        "-1",
    );
}

#[test]
fn a_fractional_index_through_an_optional_chain_reads_absent_like_node() {
    run_and_normalize(
        "rd15_fractional_optional_chain",
        FRACTIONAL_OPTIONAL_CHAIN,
        "-1",
    );
}

#[test]
fn a_dynamic_fractional_index_write_is_refused_at_runtime() {
    run_throws(
        "rd15_fractional_write",
        FRACTIONAL_WRITE,
        "is not a valid array index",
    );
}

#[test]
fn an_integral_index_in_a_coalesce_still_matches_node() {
    run_and_normalize("rd15_integral_coalesce", INTEGRAL_COALESCE, "200");
}

#[test]
fn an_integral_index_in_a_non_nullish_context_still_matches_node() {
    run_and_normalize("rd15_integral_plain", INTEGRAL_PLAIN_READ, "301");
}

#[test]
fn the_coalesce_index_is_canonicalised_at_the_index_use_site() {
    let norm = compact(&rust_of(INTEGRAL_COALESCE));
    assert!(
        norm.contains(
            "let__ts_index=ts_aot_runtime::__ts_aot_array_index_or_absent((k)asf64)asi64;"
        ),
        "a dynamic index that flows into `??` must be mapped to a canonical-or-absent index \
         through `__ts_aot_array_index_or_absent` at the index use site; got:\n{norm}"
    );
}
