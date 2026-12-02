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

fn run_node(label: &str, source: &str) -> std::process::Output {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_rd30_review_{}_{}_{}",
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
    let main = main_that_prints(label);
    let stdout = run_generated_crate(label, &rust, &main);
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

fn assert_refused_on_node_throw(label: &str, source: &str, expected_code: &str) {
    let output = run_node(label, source);
    assert!(
        !output.status.success(),
        "{label}: `node --experimental-strip-types` v26.13.1 must throw for this source; it printed \
         `{}`",
        String::from_utf8_lossy(&output.stdout).trim()
    );
    let out = compile(source);
    let codes: Vec<&str> = out
        .diagnostics
        .errors()
        .map(|diagnostic| diagnostic.code.as_str())
        .collect();
    assert!(
        codes.contains(&expected_code),
        "{label}: a statically negative array length must be refused with {expected_code} instead \
         of becoming an element; got {codes:?} with diagnostics {:?}",
        out.diagnostics
    );
    assert!(
        out.rust_source.is_none(),
        "{label}: a refused source must not emit Rust; got:\n{:?}",
        out.rust_source
    );
}

fn assert_refused(label: &str, source: &str, expected_code: &str) {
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
        "{label}: a refused source must not emit Rust"
    );
}

const NEGATIVE_LENGTH_DECLARATOR: &str = "export function got(): number { \
     const a: number[] = new Array(-1); return a[0]; }";

const NEGATIVE_LENGTH_FRACTION: &str = "export function got(): number { \
     const a: number[] = new Array(-1.5); return a.length; }";

const NEGATIVE_LENGTH_PARENTHESIZED: &str = "export function got(): number { \
     const a: number[] = new Array(-(1)); return a[0]; }";

const NEGATIVE_LENGTH_INFERRED_VARIABLE: &str = "export function got(): number { \
     const n = -1; const a: number[] = new Array(n); return a.length; }";

const NEGATIVE_LENGTH_ANNOTATED_VARIABLE: &str = "export function got(): number { \
     const n: number = -1; const a: number[] = new Array(n); return a.length; }";

const NEGATIVE_LENGTH_PARAMETER: &str = "function make(x: number): number[] { \
     return new Array(-x); } export function got(): number { return make(1).length; }";

const NEGATIVE_LENGTH_RETURN: &str = "function make(): number[] { return new Array(-1); } \
     export function got(): number { return make()[0]; }";

const NEGATIVE_LENGTH_ARGUMENT: &str = "function f(a: number[]): number { return a.length; } \
     export function got(): number { return f(new Array(-1)); }";

const NEGATIVE_LENGTH_ASSIGNMENT: &str = "export function got(): number { \
     let a: number[]; a = new Array(-1); return a.length; }";

const NEGATIVE_LENGTH_PUSH_ARGUMENT: &str = "export function got(): number { \
     const a: number[][] = []; a.push(new Array(-1)); return a[0].length; }";

const NEGATIVE_ZERO_LENGTH: &str = "export function got(): number { \
     const a: number[] = new Array(-0.0); return a.length; }";

const NEGATIVE_ZERO_INT_LENGTH: &str = "export function got(): number { \
     const a: number[] = new Array(-0); return a.length; }";

const DECLARE_STATIC_OPTIONAL: &str = "class C { declare static x: number | undefined; } \
     export function got(): number { return C.x === undefined ? 111 : 999; }";

const DECLARE_STATIC_NON_OPTIONAL: &str = "class C { declare static x: number; } \
     export function got(): number { return C.x === undefined ? 111 : 999; }";

const DECLARE_STATIC_ANY: &str = "class C { declare static x: any; } \
     export function got(): number { return C.x === undefined ? 111 : 999; }";

const DECLARE_STATIC_OPTIONAL_LOCAL: &str = "class C { declare static x: number | undefined; } \
     export function got(): number { const y = C.x; return y === undefined ? 111 : 999; }";

const DECLARE_STATIC_OPTIONAL_ARGUMENT: &str = "class C { declare static x: number | undefined; } \
     function f(v: number | undefined): number { return v === undefined ? 111 : 999; } \
     export function got(): number { return f(C.x); }";

const DECLARE_STATIC_OPTIONAL_WRITE: &str = "class C { declare static x: number | undefined; } \
     export function got(): number { C.x = 5; return C.x === undefined ? 111 : 999; }";

const DECLARE_STATIC_OPTIONAL_COMPOUND: &str = "class C { declare static x: number | undefined; } \
     export function got(): number { C.x += 5; return C.x === undefined ? 111 : 999; }";

const DECLARE_STATIC_OPTIONAL_EMPTY_BASE: &str = "class B { } \
     class C extends B { declare static x: number | undefined; } \
     export function got(): number { return C.x === undefined ? 111 : 999; }";

const UNRELATED_ELEMENT_WRITE_IN_INDEX: &str = "class H { a: number[] = [1, 2, 3]; \
     b: number[] = [0]; m(): number { this.b[0] = 7; this.a = [9, 8, 7]; return 1; } } \
     export function got(): number { const h = new H(); return h.a[h.m()]; }";

const UNRELATED_BUILTIN_IN_INDEX: &str = "class H { a: number[] = [1, 2, 3]; \
     b: number[] = [0]; m(): number { this.b.push(99); this.a = [9, 8, 7]; return 1; } } \
     export function got(): number { const h = new H(); return h.a[h.m()]; }";

const RECEIVER_BUILTIN_IN_INDEX: &str = "class H { a: number[] = [1, 2, 3]; \
     m(): number { this.a.push(99); this.a = [9, 8, 7]; return 1; } } \
     export function got(): number { const h = new H(); return h.a[h.m()]; }";

const TWO_LEVEL_UNRELATED_IN_INDEX: &str = "class G { z: number[] = [0]; \
     m(): number { this.z[0] = 7; return 1; } } \
     class H { a: number[] = [1, 2, 3]; g: G = new G(); \
     m(): number { this.g.m(); this.a = [9, 8, 7]; return 1; } } \
     export function got(): number { const h = new H(); return h.a[h.m()]; }";

const ALIASED_UNRELATED_IN_INDEX: &str = "class H { a: number[] = [1, 2, 3]; \
     b: number[] = [0]; m(): number { this.b[0] = 7; this.a = [9, 8, 7]; return 1; } } \
     export function got(): number { const h = new H(); const t = h; return t.a[t.m()]; }";

const PARAMETER_UNRELATED_IN_INDEX: &str = "class H { a: number[] = [1, 2, 3]; \
     b: number[] = [0]; m(): number { this.b[0] = 7; this.a = [9, 8, 7]; return 1; } } \
     function touch(h: H): number { return h.a[h.m()]; } \
     export function got(): number { return touch(new H()); }";

const SELF_UNRELATED_IN_INDEX: &str = "class H { a: number[] = [1, 2, 3]; \
     b: number[] = [0]; m(): number { this.b[0] = 7; this.a = [9, 8, 7]; return 1; } \
     run(): number { return this.a[this.m()]; } } \
     export function got(): number { return new H().run(); }";

const RECEIVER_ELEMENT_WRITE_IN_INDEX: &str = "class H { a: number[] = [1, 2, 3]; \
     m(): number { this.a[1] = 99; this.a = [9, 8, 7]; return 1; } } \
     export function got(): number { const h = new H(); return h.a[h.m()]; }";

const SELF_RECEIVER_ELEMENT_WRITE_IN_INDEX: &str = "class H { a: number[] = [1, 2, 3]; \
     m(): number { this.a[0] = 99; this.a = [9, 8, 7]; return 1; } \
     run(): number { return this.a[this.m()]; } } \
     export function got(): number { return new H().run(); }";

const CAPTURED_ELEMENT_WRITE_IN_INDEX: &str = "export function got(): number { \
     let arr: number[] = [1, 2, 3]; \
     const f = (): number => { arr[1] = 99; arr = [9, 8, 7]; return 1; }; return arr[f()]; }";

const CAPTURED_BUILTIN_IN_INDEX: &str = "export function got(): number { \
     let arr: number[] = [1, 2, 3]; \
     const f = (): number => { arr.push(99); arr = [9, 8, 7]; return 1; }; return arr[f()]; }";

const INDEXED_RECEIVER_SNAPSHOT: &str = "export function got(): number { \
     const rows: number[][] = [[7]]; return rows[0][(rows[0] = [42], 0)]; }";

const INDEXED_RECEIVER_ELEMENT_WRITE: &str = "export function got(): number { \
     const rows: number[][] = [[7]]; return rows[0][(rows[0][0] = 9, 0)]; }";

const PLAIN_LITERAL_TO_ANNOTATED_ARRAY: &str = "export function got(): number { \
     const a = [1, 2, 3]; const b: number[] = a; return b[0]; }";

const PLAIN_LITERAL_FRACTIONAL_WRITE: &str = "export function got(): number { \
     const a = [1, 2, 3]; a[0] = 2.5; return a[0]; }";

const PLAIN_LITERAL_FRACTIONAL_PUSH: &str = "export function got(): number { \
     const a = [1, 2, 3]; a.push(0.5); return a[3]; }";

const PLAIN_NESTED_LITERAL_FRACTIONAL_WRITE: &str = "export function got(): number { \
     const a = [[1, 2], [3, 4]]; a[0][0] = 2.5; return a[0][0]; }";

const UNION_ARRAY_ASSIGNMENT: &str = "export function got(): number { \
     const a: number[] = [1, 2, 3]; const b: (number | undefined)[] = a; return b.length; }";

const SUBCLASS_ARRAY_ASSIGNMENT: &str = "class B { x: number = 1; } \
     class D extends B { y: number = 2; } \
     export function got(): number { const d: D[] = [new D()]; const b: B[] = d; return b.length; }";

const SAME_CLASS_ARRAY_ASSIGNMENT: &str = "class B { x: number = 1; } \
     export function got(): number { const d: B[] = [new B()]; const b: B[] = d; return b.length; }";

#[test]
fn a_statically_negative_array_length_is_refused() {
    for (label, source) in [
        ("rd30_neg_length_declarator", NEGATIVE_LENGTH_DECLARATOR),
        ("rd30_neg_length_fraction", NEGATIVE_LENGTH_FRACTION),
        (
            "rd30_neg_length_parenthesized",
            NEGATIVE_LENGTH_PARENTHESIZED,
        ),
        (
            "rd30_neg_length_inferred_variable",
            NEGATIVE_LENGTH_INFERRED_VARIABLE,
        ),
        (
            "rd30_neg_length_annotated_variable",
            NEGATIVE_LENGTH_ANNOTATED_VARIABLE,
        ),
        ("rd30_neg_length_parameter", NEGATIVE_LENGTH_PARAMETER),
        ("rd30_neg_length_return", NEGATIVE_LENGTH_RETURN),
        ("rd30_neg_length_argument", NEGATIVE_LENGTH_ARGUMENT),
        ("rd30_neg_length_assignment", NEGATIVE_LENGTH_ASSIGNMENT),
        (
            "rd30_neg_length_push_argument",
            NEGATIVE_LENGTH_PUSH_ARGUMENT,
        ),
    ] {
        assert_refused_on_node_throw(label, source, "E0425");
    }
}

#[test]
fn a_negative_zero_array_length_builds_an_empty_array() {
    run_and_normalize("rd30_neg_zero_length", NEGATIVE_ZERO_LENGTH, "0");
    run_and_normalize("rd30_neg_zero_int_length", NEGATIVE_ZERO_INT_LENGTH, "0");
}

#[test]
fn a_declare_static_that_can_hold_undefined_is_read() {
    run_and_normalize(
        "rd30_declare_static_optional",
        DECLARE_STATIC_OPTIONAL,
        "111",
    );
    run_and_normalize(
        "rd30_declare_static_optional_local",
        DECLARE_STATIC_OPTIONAL_LOCAL,
        "111",
    );
    run_and_normalize(
        "rd30_declare_static_optional_argument",
        DECLARE_STATIC_OPTIONAL_ARGUMENT,
        "111",
    );
    run_and_normalize(
        "rd30_declare_static_optional_empty_base",
        DECLARE_STATIC_OPTIONAL_EMPTY_BASE,
        "111",
    );
    run_and_normalize(
        "rd30_declare_static_optional_write",
        DECLARE_STATIC_OPTIONAL_WRITE,
        "999",
    );
}

#[test]
fn a_declare_static_that_cannot_hold_undefined_is_refused() {
    assert_refused_with(
        "rd30_declare_static_non_optional",
        DECLARE_STATIC_NON_OPTIONAL,
        "E0429",
        "111",
    );
    assert_refused(
        "rd30_declare_static_optional_compound",
        DECLARE_STATIC_OPTIONAL_COMPOUND,
        "P0018",
    );
}

#[test]
fn an_any_declare_static_stays_refused() {
    assert_refused_with(
        "rd30_declare_static_any",
        DECLARE_STATIC_ANY,
        "E0429",
        "111",
    );
}

#[test]
fn an_unrelated_element_write_in_the_index_reads_the_snapshot() {
    run_and_normalize(
        "rd30_unrelated_element_write",
        UNRELATED_ELEMENT_WRITE_IN_INDEX,
        "2",
    );
    run_and_normalize("rd30_unrelated_builtin", UNRELATED_BUILTIN_IN_INDEX, "2");
    run_and_normalize("rd30_receiver_builtin", RECEIVER_BUILTIN_IN_INDEX, "2");
    run_and_normalize(
        "rd30_two_level_unrelated",
        TWO_LEVEL_UNRELATED_IN_INDEX,
        "2",
    );
}

#[test]
fn an_unrelated_element_write_through_an_alias_or_parameter_reads_the_snapshot() {
    run_and_normalize("rd30_aliased_unrelated", ALIASED_UNRELATED_IN_INDEX, "2");
    run_and_normalize(
        "rd30_parameter_unrelated",
        PARAMETER_UNRELATED_IN_INDEX,
        "2",
    );
    run_and_normalize("rd30_self_unrelated", SELF_UNRELATED_IN_INDEX, "2");
}

#[test]
fn an_element_write_of_the_index_receiver_stays_refused() {
    assert_refused_with(
        "rd30_receiver_element_write",
        RECEIVER_ELEMENT_WRITE_IN_INDEX,
        "E0427",
        "99",
    );
    assert_refused_with(
        "rd30_self_receiver_element_write",
        SELF_RECEIVER_ELEMENT_WRITE_IN_INDEX,
        "E0427",
        "2",
    );
}

#[test]
fn a_captured_element_write_or_builtin_of_the_index_receiver_stays_refused() {
    assert_refused_with(
        "rd30_captured_element_write",
        CAPTURED_ELEMENT_WRITE_IN_INDEX,
        "E0427",
        "99",
    );
    assert_refused_with(
        "rd30_captured_builtin",
        CAPTURED_BUILTIN_IN_INDEX,
        "E0427",
        "2",
    );
}

#[test]
fn an_indexed_receiver_snapshot_is_preserved() {
    run_and_normalize(
        "rd30_indexed_receiver_snapshot",
        INDEXED_RECEIVER_SNAPSHOT,
        "7",
    );
    run_and_normalize(
        "rd30_indexed_receiver_element_write",
        INDEXED_RECEIVER_ELEMENT_WRITE,
        "9",
    );
}

#[test]
fn a_plain_integer_array_literal_is_a_number_array() {
    run_and_normalize(
        "rd30_plain_literal_to_annotated",
        PLAIN_LITERAL_TO_ANNOTATED_ARRAY,
        "1",
    );
    run_and_normalize(
        "rd30_plain_literal_fractional_write",
        PLAIN_LITERAL_FRACTIONAL_WRITE,
        "2.5",
    );
    run_and_normalize(
        "rd30_plain_literal_fractional_push",
        PLAIN_LITERAL_FRACTIONAL_PUSH,
        "0.5",
    );
    run_and_normalize(
        "rd30_plain_nested_literal_fractional_write",
        PLAIN_NESTED_LITERAL_FRACTIONAL_WRITE,
        "2.5",
    );
}

#[test]
fn an_array_assignment_with_a_different_element_type_is_refused() {
    assert_refused_with(
        "rd30_union_array_assignment",
        UNION_ARRAY_ASSIGNMENT,
        "E0430",
        "3",
    );
    assert_refused_with(
        "rd30_subclass_array_assignment",
        SUBCLASS_ARRAY_ASSIGNMENT,
        "E0430",
        "1",
    );
    run_and_normalize(
        "rd30_same_class_array_assignment",
        SAME_CLASS_ARRAY_ASSIGNMENT,
        "1",
    );
}
