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

fn run_node(label: &str, source: &str) -> std::process::Output {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_rd49_review_{}_{}_{}",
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

fn run_and_normalize(label: &str, source: &str, expected: &str) {
    assert_eq!(
        node_prints(label, source),
        expected,
        "{label}: `node --experimental-strip-types` v26.13.1 prints {expected} for this source"
    );
    let rust = rust_of(source);
    let stdout = run_generated_crate(label, &rust, &main_that_prints(label));
    let printed = stdout.lines().last().unwrap_or_default().trim().to_owned();
    assert_eq!(
        printed, expected,
        "{label}: the generated crate must print {expected}; got `{printed}` with stdout:\n{stdout}"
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

fn assert_refused_mentioning(
    label: &str,
    source: &str,
    expected_code: &str,
    node_value: &str,
    needle: &str,
) {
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
    let joined = out
        .diagnostics
        .errors()
        .map(|diagnostic| diagnostic.message.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        joined.contains(needle),
        "{label}: the refusal must mention {needle:?}; got:\n{joined}"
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
         which this target cannot reproduce, so the crate must abort instead of answering"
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

const PUSH_THEN_REBIND: &str = "class H { a: number[] = [1, 2, 3]; \
     m(): number { this.a.push(9); this.a = [9, 8, 7]; return 3; } } \
     export function got(): number { const h = new H(); return h.a[h.m()]; }";

const PUSH_THEN_REBIND_INDEX_ONE: &str = "class H { a: number[] = [1, 2, 3]; \
     m(): number { this.a.push(99); this.a = [9, 8, 7]; return 1; } } \
     export function got(): number { const h = new H(); return h.a[h.m()]; }";

const PUSH_TWICE_THEN_REBIND: &str = "class H { a: number[] = [1, 2, 3]; \
     m(): number { this.a.push(9); this.a.push(8); this.a = [9, 8, 7]; return 4; } } \
     export function got(): number { const h = new H(); return h.a[h.m()]; }";

const PUSH_THEN_REBIND_INDEX_ZERO: &str = "class H { a: number[] = [1, 2, 3]; \
     m(): number { this.a.push(9); this.a = [9, 8, 7]; return 0; } } \
     export function got(): number { const h = new H(); return h.a[h.m()]; }";

const PUSH_WITHOUT_REBIND: &str = "class H { a: number[] = [1, 2, 3]; \
     m(): number { this.a.push(99); return 1; } } \
     export function got(): number { const h = new H(); return h.a[h.m()]; }";

const UNSHIFT_THEN_REBIND: &str = "class H { a: number[] = [1, 2, 3]; \
     m(): number { this.a.unshift(9); this.a = [9, 8, 7]; return 1; } } \
     export function got(): number { const h = new H(); return h.a[h.m()]; }";

const SPLICE_THEN_REBIND: &str = "class H { a: number[] = [1, 2, 3]; \
     m(): number { this.a.splice(1, 1, 9); this.a = [9, 8, 7]; return 1; } } \
     export function got(): number { const h = new H(); return h.a[h.m()]; }";

#[test]
fn an_appending_index_of_a_snapshot_receiver_is_refused_at_run_time() {
    assert_aborts_with("rd49_push_then_rebind", PUSH_THEN_REBIND, "9", "RangeError");
    assert_aborts_with(
        "rd49_push_twice_then_rebind",
        PUSH_TWICE_THEN_REBIND,
        "8",
        "RangeError",
    );
}

#[test]
fn an_index_below_the_appended_length_still_reads_the_snapshot() {
    run_and_normalize(
        "rd49_push_then_rebind_index_one",
        PUSH_THEN_REBIND_INDEX_ONE,
        "2",
    );
    run_and_normalize(
        "rd49_push_then_rebind_index_zero",
        PUSH_THEN_REBIND_INDEX_ZERO,
        "1",
    );
    run_and_normalize("rd49_push_without_rebind", PUSH_WITHOUT_REBIND, "2");
}

#[test]
fn a_shift_appending_index_of_a_snapshot_receiver_stays_refused() {
    assert_refused_with(
        "rd49_unshift_then_rebind",
        UNSHIFT_THEN_REBIND,
        "E0427",
        "1",
    );
    assert_refused_with("rd49_splice_then_rebind", SPLICE_THEN_REBIND, "E0427", "9");
}

const NEGATIVE_ZERO_STORE: &str = "export function got(): number { \
     const a: i64[] = [1, 2, 3]; a[0] = -0; return 1 / a[0]; }";

const NEGATIVE_ZERO_FLOAT_LITERAL: &str = "export function got(): number { \
     const a: i64[] = [1, 2, 3]; a[0] = -0.0; return 1 / a[0]; }";

const NEGATIVE_ZERO_PRODUCT: &str = "export function got(): number { \
     const a: i64[] = [1, 2, 3]; a[0] = 0 * -1; return 1 / a[0]; }";

const NEGATIVE_ZERO_PUSH: &str = "export function got(): number { \
     const a: i64[] = [1, 2, 3]; a.push(-0); return 1 / a[3]; }";

const NEGATIVE_ZERO_LITERAL_ELEMENT: &str = "export function got(): number { \
     const a: i64[] = [-0]; return 1 / a[0]; }";

const NEGATIVE_ZERO_I8: &str = "export function got(): number { \
     const a: i8[] = [1, 2, 3]; a[0] = -0; return 1 / a[0]; }";

const NEGATIVE_ZERO_U8: &str = "export function got(): number { \
     const a: u8[] = [1, 2, 3]; a[0] = -0; return 1 / a[0]; }";

const NEGATIVE_ZERO_U64: &str = "export function got(): number { \
     const a: u64[] = [1, 2, 3]; a[0] = -0; return 1 / a[0]; }";

const NEGATIVE_ZERO_COMPUTED: &str = "export function got(): number { \
     const a: i64[] = [1, 2, 3]; const v = 0; a[0] = -v; return 1 / a[0]; }";

const NEGATIVE_ZERO_NUMBER_ARRAY: &str = "export function got(): number { \
     const a: number[] = [1, 2, 3]; a[0] = -0; return 1 / a[0] < 0 ? 1 : 0; }";

const NEGATIVE_ZERO_NUMBER_LITERAL: &str = "export function got(): number { \
     const a: number[] = [-0]; return 1 / a[0] < 0 ? 1 : 0; }";

const NEGATIVE_ZERO_CONVERSION: &str = "export function got(): number { \
     const a: number[] = [-0]; const b: i64[] = a; return 1 / b[0]; }";

#[test]
fn a_provably_negative_zero_store_into_an_integer_element_is_refused() {
    for (label, source) in [
        ("rd49_negzero_store", NEGATIVE_ZERO_STORE),
        ("rd49_negzero_float_literal", NEGATIVE_ZERO_FLOAT_LITERAL),
        ("rd49_negzero_product", NEGATIVE_ZERO_PRODUCT),
        ("rd49_negzero_push", NEGATIVE_ZERO_PUSH),
        (
            "rd49_negzero_literal_element",
            NEGATIVE_ZERO_LITERAL_ELEMENT,
        ),
        ("rd49_negzero_i8", NEGATIVE_ZERO_I8),
        ("rd49_negzero_u8", NEGATIVE_ZERO_U8),
        ("rd49_negzero_u64", NEGATIVE_ZERO_U64),
    ] {
        assert_refused_mentioning(label, source, "E0430", "-Infinity", "negative zero");
    }
}

#[test]
fn a_computed_negative_zero_store_aborts_in_the_generated_crate() {
    assert_aborts_with(
        "rd49_negzero_computed",
        NEGATIVE_ZERO_COMPUTED,
        "-Infinity",
        "RangeError",
    );
    assert_aborts_with(
        "rd49_negzero_conversion",
        NEGATIVE_ZERO_CONVERSION,
        "-Infinity",
        "RangeError",
    );
}

#[test]
fn a_number_array_element_keeps_negative_zero_exactly() {
    run_and_normalize("rd49_negzero_number_array", NEGATIVE_ZERO_NUMBER_ARRAY, "1");
    run_and_normalize(
        "rd49_negzero_number_literal",
        NEGATIVE_ZERO_NUMBER_LITERAL,
        "1",
    );
}

const INLINE_BINARY_LITERAL: &str = "export function got(): number { \
     const a = 1; const b = 2; return [a + b][0]; }";

const INLINE_LOCAL_LITERAL: &str = "export function got(): number { \
     const a = 1; return [a][0]; }";

const INLINE_BINARY_LITERAL_PLUS_ONE: &str = "export function got(): number { \
     const a = 1; const b = 2; return [a + b][0] + 1; }";

const BOUND_BINARY_LITERAL: &str = "export function got(): number { \
     const a = 1; const b = 2; const t = [a + b]; return t[0]; }";

const INLINE_CALL_LITERAL: &str = "let calls = 0; \
     function f(): number { calls = calls + 1; return calls; } \
     export function got(): number { return [f()][0] * 10 + calls; }";

const INLINE_INDEX_LITERAL: &str = "export function got(): number { \
     const a = [4]; return [a[0]][0]; }";

const INLINE_STRING_LITERAL: &str = "export function got(): number { return ['x'][0].length; }";

const INLINE_BOOL_LITERAL: &str = "export function got(): boolean { return [true][0]; }";

const INLINE_OBJECT_LITERAL: &str = "export function got(): number { \
     const o = { x: 1 }; return [o][0].x; }";

const INLINE_ARRAY_LITERAL: &str = "export function got(): number { \
     const inner = [7]; return [inner][0][0]; }";

const INLINE_CLASS_LITERAL: &str = "class C { x = 3; } \
     export function got(): number { return [new C()][0].x; }";

const INLINE_MIXED_LITERAL: &str = "export function got(): number { \
     const a = 1; const b = 2; return [a + b, 5][0]; }";

const MULTI_ELEMENT_LITERAL: &str = "export function got(): number { \
     const a = 1; const b = 2; return [a, b, 3][1]; }";

#[test]
fn a_single_element_array_literal_indexed_inline_is_an_array() {
    run_and_normalize("rd49_inline_binary_literal", INLINE_BINARY_LITERAL, "3");
    run_and_normalize("rd49_inline_local_literal", INLINE_LOCAL_LITERAL, "1");
    run_and_normalize(
        "rd49_inline_binary_literal_plus_one",
        INLINE_BINARY_LITERAL_PLUS_ONE,
        "4",
    );
    run_and_normalize("rd49_bound_binary_literal", BOUND_BINARY_LITERAL, "3");
    run_and_normalize("rd49_inline_call_literal", INLINE_CALL_LITERAL, "11");
    run_and_normalize("rd49_inline_index_literal", INLINE_INDEX_LITERAL, "4");
    run_and_normalize("rd49_inline_string_literal", INLINE_STRING_LITERAL, "1");
    run_and_normalize("rd49_inline_bool_literal", INLINE_BOOL_LITERAL, "true");
    run_and_normalize("rd49_inline_object_literal", INLINE_OBJECT_LITERAL, "1");
    run_and_normalize("rd49_inline_array_literal", INLINE_ARRAY_LITERAL, "7");
    run_and_normalize("rd49_inline_class_literal", INLINE_CLASS_LITERAL, "3");
    run_and_normalize("rd49_inline_mixed_literal", INLINE_MIXED_LITERAL, "3");
}

#[test]
fn a_multi_element_array_literal_is_unchanged() {
    run_and_normalize("rd49_multi_element_literal", MULTI_ELEMENT_LITERAL, "2");
}
