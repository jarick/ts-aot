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

fn error_codes(source: &str) -> Vec<String> {
    let out = compile(source);
    out.diagnostics
        .errors()
        .map(|diagnostic| diagnostic.code.as_str().to_owned())
        .collect()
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
        "ts_aot_rd28_review_{}_{}_{}",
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

const DECLARE_KEEPS_BASE_INITIALIZER: &str = "class Base { x: number | undefined = 7; } \
     class Derived extends Base { declare x: number | undefined; } \
     export function got(): number { const d = new Derived(); return d.x === undefined ? 111 : 999; }";

const DECLARE_FRESH_FIELD: &str = "class A { } \
     class B extends A { declare x: number | undefined; } \
     export function got(): number { const b = new B(); return b.x === undefined ? 111 : 999; }";

const DECLARE_THREE_LEVEL_CHAIN: &str = "class A { x: number | undefined = 1; } \
     class B extends A { declare x: number | undefined; } \
     class C extends B { } \
     export function got(): number { const c = new C(); return c.x === undefined ? 111 : 999; }";

const DECLARE_KEEPS_SIDE_EFFECT_INITIALIZER: &str = "let n = 0; \
     function mark(v: number): number { n = n + 1; return v; } \
     class A { x: number | undefined = mark(7); } \
     class B extends A { declare x: number | undefined; } \
     export function got(): number { const b = new B(); return n * 10 + (b.x === undefined ? 1 : 9); }";

const PLAIN_FIELD_WITHOUT_INITIALIZER_RESETS: &str = "class Base { x: number | undefined = 7; } \
     class Derived extends Base { x: number | undefined; } \
     export function got(): number { const d = new Derived(); return d.x === undefined ? 111 : 999; }";

const DECLARE_NON_OPTIONAL_FIELD: &str = "class Base { x: number = 7; } \
     class Derived extends Base { declare x: number; } \
     export function got(): number { const d = new Derived(); return d.x; }";

const NEW_ARRAY_ZERO_DECLARATOR: &str = "export function got(): number { \
     const a: number[] = new Array(0); return a.length; }";

const NEW_ARRAY_ELEMENTS_RETURN: &str = "function make(): number[] { return new Array(1, 2, 3); } \
     export function got(): number { const a = make(); return a[0] * 100 + a[1] * 10 + a[2]; }";

const NEW_ARRAY_ARGUMENTS: &str = "function f(a: number[]): number { return a.length; } \
     export function got(): number { return f(new Array(0)) + f(new Array(1, 2, 3)); }";

const NEW_ARRAY_ASSIGNMENT: &str = "export function got(): number { \
     let a: number[]; a = new Array(1, 2); return a[0] + a[1]; }";

const NEW_ARRAY_ZERO_ASSIGNMENT: &str = "export function got(): number { \
     let a: number[]; a = new Array(0); return a.length; }";

const NEW_ARRAY_PUSH_ARGUMENT: &str = "export function got(): number { \
     const a: number[][] = []; a.push(new Array(1, 2)); return a[0][0] + a[0][1]; }";

const NEW_ARRAY_TERNARY_ARGUMENT: &str = "function f(a: number[]): number { return a.length; } \
     export function got(): number { const c = true; \
     return f(c ? new Array(0) : new Array(1, 2)) * 10 + f(c ? new Array(1, 2, 3) : new Array(0)); }";

const NEW_ARRAY_VARIABLE_LENGTH: &str = "export function got(): number { \
     const n = 3; const a: number[] = new Array(n); return a.length; }";

const NEW_ARRAY_LITERAL_LENGTH: &str = "export function got(): number { \
     const a: number[] = new Array(3); return a.length; }";

const SHADOWED_ARRAY_CLASS: &str = "export function got(): number { \
     class Array { n: number = 2; } return new Array().n; }";

const INDEX_KEY_MUTATES_HOLDER_ELEMENTS: &str = "class Holder { a: number[] = [1, 2, 3]; \
     b: number[] = [0]; m(): number { this.a[1] = 99; this.b = [7]; return 1; } } \
     export function got(): number { const h = new Holder(); return h.a[h.m()]; }";

const CAPTURED_KEY_MUTATES_ELEMENTS: &str = "export function got(): number { \
     let arr: number[] = [1, 2, 3]; \
     const f = (): number => { arr[1] = 99; return 1; }; return arr[f()]; }";

const FIELD_OVERRIDE_THREE_LEVELS: &str = "class A { x = 1; } class B extends A { x = 2; } \
     class C extends B { x = 3; } \
     export function got(): number { return new C().x; }";

const FIELD_OVERRIDE_FOUR_LEVELS: &str = "class A { x = 1; } class B extends A { x = 2; } \
     class C extends B { x = 3; } class D extends C { x = 4; } \
     export function got(): number { return new D().x; }";

const FIELD_OVERRIDE_ACROSS_A_GAP: &str = "class A { x = 1; z = 9; } class B extends A { } \
     class C extends B { x = 3; w = 7; } \
     export function got(): number { const c = new C(); return c.x * 100 + c.z * 10 + c.w % 10; }";

const OPTIONAL_ARRAY_LITERAL_INITIALIZER: &str = "export function got(): number { \
     const a: number[] | undefined = [1, 2, 3]; return a!.length; }";

const OPTIONAL_ARRAY_NEW_INITIALIZER: &str = "export function got(): number { \
     const a: number[] | undefined = new Array(1, 2, 3); return a!.length; }";

const DECLARE_TWO_LEVEL_CHAIN_KEEPS_THE_BASE_INITIALIZER: &str = "class A { x: number | undefined = 7; } \
     class B extends A { declare x: number | undefined; } \
     class C extends B { declare x: number | undefined; } \
     export function got(): number { const c = new C(); return c.x === undefined ? 111 : 999; }";

const DECLARE_STATIC_HAS_NO_RUNTIME_STORAGE: &str = "class C { declare static x: number; } \
     export function got(): number { return C.x === undefined ? 111 : 999; }";

const DECLARE_THREE_LEVEL_SIDE_EFFECT: &str = "let n = 0; \
     function mark(v: number): number { n = n + 1; return v; } \
     class A { x: number | undefined = mark(7); } \
     class B extends A { declare x: number | undefined; } \
     class C extends B { } \
     export function got(): number { const c = new C(); return n * 10 + (c.x === undefined ? 1 : 9); }";

const DECLARE_NON_OPTIONAL_THREE_LEVEL: &str = "class Base { x: number = 7; } \
     class Derived extends Base { declare x: number; } class Sub extends Derived { } \
     export function got(): number { const s = new Sub(); return s.x; }";

const NEW_ARRAY_ZERO_FLOAT_DECLARATOR: &str = "export function got(): number { \
     const a: number[] = new Array(0.0); return a.length; }";

const NEW_ARRAY_NO_ARGUMENTS_DECLARATOR: &str = "export function got(): number { \
     const a: number[] = new Array(); return a.length; }";

const NEW_ARRAY_ELEMENTS_DECLARATOR: &str = "export function got(): number { \
     const a: number[] = new Array(1, 2, 3); return a[0] + a[1] + a[2]; }";

const SHADOWED_ARRAY_CLASS_AT_MODULE_SCOPE: &str = "class Array { n: number = 2; } \
     export function got(): number { return new Array().n; }";

const FIELD_OVERRIDE_ACROSS_A_GAP_RUNS_IN_ORDER: &str = "const log: number[] = []; \
     function mark(v: number): number { log.push(v); return v; } \
     class A { z: number = mark(1); x: number = mark(2); } class B extends A { } \
     class C extends B { x: number = mark(3); w: number = mark(4); } \
     export function got(): number { const c = new C(); \
       return log[0] * 1000 + log[1] * 100 + log[2] * 10 + log[3]; }";

const NEW_ARRAY_NUMERIC_LITERALS_IN_A_GENERIC_ARGUMENT: &str = "function id<T>(v: T): T { return v; } \
     export function got(): number { const a: number[] = id(new Array(1, 2, 3)); \
       return a[0] + a.length; }";

const NEW_ARRAY_NUMERIC_LITERALS_IN_AN_INFERRED_LOCAL: &str = "export function got(): number { \
     const a = new Array(1, 2, 3); const b: number[] = a; return b[0] + a.length; }";

const NEW_ARRAY_MIXED_NUMERIC_LITERALS: &str = "export function got(): number { \
     const a = new Array(1, 2.5); const b: number[] = a; return a[0] + b[1]; }";

const NEW_ARRAY_BOOLEAN_LITERAL: &str = "export function got(): number { \
     const a = new Array(true); return a[0] ? 1 : 0; }";

const NEW_ARRAY_STRING_LITERAL: &str = "export function got(): number { \
     const a = new Array(\"a\"); return a[0].length; }";

const INDEX_KEY_MUTATES_AND_REBINDS_HOLDER_ELEMENTS: &str = "class Holder { \
     a: number[] = [1, 2, 3]; \
     m(): number { this.a[1] = 99; this.a = [9, 8, 7]; return 1; } } \
     export function got(): number { const h = new Holder(); return h.a[h.m()]; }";

const CAPTURED_KEY_MUTATES_AND_REBINDS_ELEMENTS: &str = "export function got(): number { \
     let arr: number[] = [1, 2, 3]; \
     const f = (): number => { arr[1] = 99; arr = [9, 8, 7]; return 1; }; return arr[f()]; }";

const INDEX_KEY_MUTATES_WITHOUT_A_REBIND: &str = "class Holder { a: number[] = [1, 2, 3]; \
     m(): number { this.a[1] = 99; return 1; } } \
     export function got(): number { const h = new Holder(); return h.a[h.m()]; }";

const INDEX_KEY_REBINDS_WITHOUT_A_MUTATION: &str = "class Holder { a: number[] = [1, 2, 3]; \
     m(): number { this.a = [9, 8, 7]; return 1; } } \
     export function got(): number { const h = new Holder(); return h.a[h.m()]; }";

const NON_OPTIONAL_FIELD_WITHOUT_INITIALIZER: &str = "class Base { x: number = 7; } \
     class Derived extends Base { x: number; } \
     export function got(): number { const d = new Derived(); \
       return d.x === undefined ? 111 : 999; }";

const NEW_ARRAY_ARGUMENT_ELEMENT_MISMATCH: &str = "function f(a: number[]): number { return a.length; } \
     export function got(): number { return f(new Array(\"a\", \"b\")); }";

const NEW_ARRAY_DECLARATOR_ELEMENT_MISMATCH: &str = "export function got(): number { \
     const a: string[] = new Array(1, 2, 3); return a.length; }";

const NEW_ARRAY_OPTIONAL_DECLARATOR_ELEMENT_MISMATCH: &str = "export function got(): number { \
     const a: string[] | undefined = new Array(1, 2, 3); return a!.length; }";

const ARRAY_LOCAL_ELEMENT_MISMATCH: &str = "export function got(): number { \
     const s: string[] = [\"a\"]; const n: number[] = s; return n.length; }";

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

#[test]
fn a_declare_field_keeps_the_base_initializer() {
    run_and_normalize(
        "rd28_declare_keeps_init",
        DECLARE_KEEPS_BASE_INITIALIZER,
        "999",
    );
    run_and_normalize(
        "rd28_declare_keeps_init_two_levels",
        DECLARE_TWO_LEVEL_CHAIN_KEEPS_THE_BASE_INITIALIZER,
        "999",
    );
}

#[test]
fn a_declare_field_absent_from_the_base_defaults_to_undefined() {
    run_and_normalize("rd28_declare_fresh", DECLARE_FRESH_FIELD, "111");
    assert_refused_with(
        "rd28_declare_static",
        DECLARE_STATIC_HAS_NO_RUNTIME_STORAGE,
        "E0429",
        "111",
    );
}

#[test]
fn a_declare_field_in_a_three_level_chain_keeps_the_base_initializer() {
    run_and_normalize("rd28_declare_three", DECLARE_THREE_LEVEL_CHAIN, "999");
}

#[test]
fn a_declare_field_keeps_a_base_initializer_with_side_effects() {
    run_and_normalize(
        "rd28_declare_side",
        DECLARE_KEEPS_SIDE_EFFECT_INITIALIZER,
        "19",
    );
    run_and_normalize(
        "rd28_declare_side_three_levels",
        DECLARE_THREE_LEVEL_SIDE_EFFECT,
        "19",
    );
}

#[test]
fn a_plain_own_field_without_an_initializer_still_resets() {
    run_and_normalize(
        "rd28_plain_no_init",
        PLAIN_FIELD_WITHOUT_INITIALIZER_RESETS,
        "111",
    );
}

#[test]
fn a_declare_field_on_a_non_optional_field_keeps_the_base_value() {
    run_and_normalize("rd28_declare_non_optional", DECLARE_NON_OPTIONAL_FIELD, "7");
    run_and_normalize(
        "rd28_declare_non_optional_three_levels",
        DECLARE_NON_OPTIONAL_THREE_LEVEL,
        "7",
    );
}

#[test]
fn new_array_zero_compiles_in_a_declarator() {
    run_and_normalize("rd28_new_zero_decl", NEW_ARRAY_ZERO_DECLARATOR, "0");
}

#[test]
fn new_array_elements_compile_in_a_return_statement() {
    run_and_normalize("rd28_new_elements_return", NEW_ARRAY_ELEMENTS_RETURN, "123");
}

#[test]
fn new_array_zero_and_elements_compile_in_argument_position() {
    run_and_normalize("rd28_new_args", NEW_ARRAY_ARGUMENTS, "3");
}

#[test]
fn new_array_elements_compile_in_assignment_position() {
    run_and_normalize("rd28_new_assign", NEW_ARRAY_ASSIGNMENT, "3");
}

#[test]
fn new_array_zero_compiles_in_assignment_position() {
    run_and_normalize("rd28_new_zero_assign", NEW_ARRAY_ZERO_ASSIGNMENT, "0");
}

#[test]
fn new_array_elements_compile_in_a_push_argument() {
    run_and_normalize("rd28_new_push", NEW_ARRAY_PUSH_ARGUMENT, "3");
}

#[test]
fn new_array_compiles_nested_in_a_ternary_argument() {
    run_and_normalize("rd28_new_ternary", NEW_ARRAY_TERNARY_ARGUMENT, "3");
}

#[test]
fn new_array_with_a_variable_length_is_refused() {
    let codes = error_codes(NEW_ARRAY_VARIABLE_LENGTH);
    assert!(
        codes.iter().any(|code| code == "E0425"),
        "`new Array(n)` must stay refused; got {codes:?}"
    );
    run_and_normalize(
        "rd28_new_elements_declarator",
        NEW_ARRAY_ELEMENTS_DECLARATOR,
        "6",
    );
}

#[test]
fn new_array_with_a_literal_length_is_refused() {
    let codes = error_codes(NEW_ARRAY_LITERAL_LENGTH);
    assert!(
        codes.iter().any(|code| code == "E0425"),
        "`new Array(3)` must stay refused; got {codes:?}"
    );
    run_and_normalize(
        "rd28_new_zero_float_declarator",
        NEW_ARRAY_ZERO_FLOAT_DECLARATOR,
        "0",
    );
    run_and_normalize(
        "rd28_new_no_arguments_declarator",
        NEW_ARRAY_NO_ARGUMENTS_DECLARATOR,
        "0",
    );
}

#[test]
fn a_shadowed_array_class_is_still_constructed() {
    run_and_normalize("rd28_shadowed_array", SHADOWED_ARRAY_CLASS, "2");
    run_and_normalize(
        "rd28_shadowed_array_module",
        SHADOWED_ARRAY_CLASS_AT_MODULE_SCOPE,
        "2",
    );
}

#[test]
fn an_index_key_that_mutates_holder_elements_reads_the_new_value() {
    run_and_normalize("rd28_index_holder", INDEX_KEY_MUTATES_HOLDER_ELEMENTS, "99");
}

#[test]
fn a_captured_index_key_that_mutates_elements_reads_the_new_value() {
    run_and_normalize("rd28_index_captured", CAPTURED_KEY_MUTATES_ELEMENTS, "99");
}

#[test]
fn a_three_level_field_override_declares_the_field_once() {
    run_and_normalize("rd28_override_three", FIELD_OVERRIDE_THREE_LEVELS, "3");
}

#[test]
fn a_four_level_field_override_declares_the_field_once() {
    run_and_normalize("rd28_override_four", FIELD_OVERRIDE_FOUR_LEVELS, "4");
}

#[test]
fn a_field_override_across_a_gap_keeps_one_field() {
    run_and_normalize("rd28_override_gap", FIELD_OVERRIDE_ACROSS_A_GAP, "397");
    run_and_normalize(
        "rd28_override_gap_order",
        FIELD_OVERRIDE_ACROSS_A_GAP_RUNS_IN_ORDER,
        "1234",
    );
}

#[test]
fn new_array_numeric_literals_are_numbers_in_a_generic_argument() {
    run_and_normalize(
        "rd28_new_generic_argument",
        NEW_ARRAY_NUMERIC_LITERALS_IN_A_GENERIC_ARGUMENT,
        "4",
    );
}

#[test]
fn new_array_numeric_literals_are_numbers_in_an_inferred_local() {
    run_and_normalize(
        "rd28_new_inferred_local",
        NEW_ARRAY_NUMERIC_LITERALS_IN_AN_INFERRED_LOCAL,
        "4",
    );
}

#[test]
fn new_array_mixed_numeric_literals_are_numbers() {
    run_and_normalize(
        "rd28_new_mixed_literals",
        NEW_ARRAY_MIXED_NUMERIC_LITERALS,
        "3.5",
    );
}

#[test]
fn new_array_boolean_and_string_literals_keep_their_element_type() {
    run_and_normalize("rd28_new_bool_literal", NEW_ARRAY_BOOLEAN_LITERAL, "1");
    run_and_normalize("rd28_new_string_literal", NEW_ARRAY_STRING_LITERAL, "1");
}

#[test]
fn an_index_key_that_mutates_and_rebinds_the_receiver_is_refused() {
    assert_refused_with(
        "rd28_index_mutate_and_rebind",
        INDEX_KEY_MUTATES_AND_REBINDS_HOLDER_ELEMENTS,
        "E0427",
        "99",
    );
}

#[test]
fn a_captured_index_key_that_mutates_and_rebinds_the_receiver_is_refused() {
    assert_refused_with(
        "rd28_index_captured_mutate_and_rebind",
        CAPTURED_KEY_MUTATES_AND_REBINDS_ELEMENTS,
        "E0427",
        "99",
    );
}

#[test]
fn an_index_key_that_mutates_without_a_rebind_still_reads_the_new_value() {
    run_and_normalize(
        "rd28_index_mutate_only",
        INDEX_KEY_MUTATES_WITHOUT_A_REBIND,
        "99",
    );
}

#[test]
fn an_index_key_that_rebinds_without_a_mutation_still_reads_the_old_value() {
    run_and_normalize(
        "rd28_index_rebind_only",
        INDEX_KEY_REBINDS_WITHOUT_A_MUTATION,
        "2",
    );
}

#[test]
fn a_non_optional_field_without_an_initializer_over_an_inherited_one_is_refused() {
    assert_refused_with(
        "rd28_plain_field_non_optional",
        NON_OPTIONAL_FIELD_WITHOUT_INITIALIZER,
        "E0428",
        "111",
    );
}

#[test]
fn a_new_array_argument_with_a_mismatched_element_type_is_refused() {
    assert_refused_with(
        "rd28_new_array_argument_mismatch",
        NEW_ARRAY_ARGUMENT_ELEMENT_MISMATCH,
        "E0430",
        "2",
    );
}

#[test]
fn a_new_array_declarator_with_a_mismatched_element_type_is_refused() {
    assert_refused_with(
        "rd28_new_array_declarator_mismatch",
        NEW_ARRAY_DECLARATOR_ELEMENT_MISMATCH,
        "E0430",
        "3",
    );
    assert_refused_with(
        "rd28_new_array_optional_declarator_mismatch",
        NEW_ARRAY_OPTIONAL_DECLARATOR_ELEMENT_MISMATCH,
        "E0430",
        "3",
    );
}

#[test]
fn an_array_local_with_a_mismatched_element_type_is_refused() {
    assert_refused_with(
        "rd28_array_local_mismatch",
        ARRAY_LOCAL_ELEMENT_MISMATCH,
        "E0430",
        "1",
    );
}

#[test]
fn an_optional_array_literal_initializer_compiles() {
    run_and_normalize(
        "rd28_optional_literal",
        OPTIONAL_ARRAY_LITERAL_INITIALIZER,
        "3",
    );
}

#[test]
fn an_optional_new_array_initializer_compiles() {
    run_and_normalize("rd28_optional_new", OPTIONAL_ARRAY_NEW_INITIALIZER, "3");
}
