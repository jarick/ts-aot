use std::sync::atomic::{AtomicU64, Ordering};

use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};
use ts_aot_test_support::{check_generated_crate, run_generated_crate};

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

fn node_prints(label: &str, source: &str) -> String {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_rd87_node_{}_{}_{}",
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

fn sync_main(package: &str) -> String {
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\nstruct NoHost;\nimpl Host for NoHost {{}}\n\n\
         fn main() {{\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    \
         println!(\"{{}}\", {package}::got(&ctx));\n}}\n"
    )
}

fn init_sync_main(package: &str) -> String {
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\nstruct NoHost;\nimpl Host for NoHost {{}}\n\n\
         fn main() {{\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    {package}::__ts_aot_init();\n    \
         println!(\"{{}}\", {package}::got(&ctx));\n}}\n"
    )
}

fn emitted(label: &str, source: &str) -> String {
    let out = compile(source);
    assert!(
        !out.has_errors(),
        "{label}: the source must compile through the full pipeline; got {:?}",
        out.diagnostics
    );
    out.rust_source
        .expect("emit-crate must populate rust_source")
}

#[track_caller]
fn assert_matches_node(label: &str, source: &str, expected: &str) -> String {
    let node = node_prints(label, source);
    assert_eq!(
        node, expected,
        "{label}: the node oracle must produce the fixture's documented value"
    );
    let rust = emitted(label, source);
    check_generated_crate(label, &rust);
    let stdout = run_generated_crate(label, &rust, &sync_main(label));
    assert_eq!(
        stdout.trim(),
        node,
        "{label}: the generated crate must print what node --experimental-strip-types prints; \
         rust:\n{rust}"
    );
    rust
}

#[track_caller]
fn assert_refused(label: &str, source: &str, code: &str) {
    let out = compile(source);
    assert!(
        out.has_errors(),
        "{label}: the source must be refused; got {:?}",
        out.diagnostics
    );
    assert!(
        out.rust_source.is_none(),
        "{label}: a refused source must not emit a crate; got:\n{:?}",
        out.rust_source
    );
    assert!(
        out.diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code.as_str() == code),
        "{label}: the refusal must be reported as {code}; got {:?}",
        out.diagnostics
    );
}

#[track_caller]
fn assert_refused_with_node(label: &str, source: &str, node: &str, code: &str) {
    assert_eq!(
        node_prints(label, source),
        node,
        "{label}: the node oracle documents the value the refusal keeps out of the crate"
    );
    assert_refused(label, source, code);
}

const PROGRAM_TEMPLATE: &str = "
function* gen(x: number): Generator<number> { yield x; }
function f(a: i64): number { return a; }
DECLARATIONS
export function got(): number { let n: i64 = 0; for (const v of gen(1.5)) { n = n + v; } BODY }
";

fn program(declarations: &str, body: &str) -> String {
    PROGRAM_TEMPLATE
        .replace("DECLARATIONS", declarations)
        .replace("BODY", body)
}

const COMPARE_SOURCE: &str = "
function f(a: i64): number { return a; }
export function got(): number { return (1 / f(-0.0 + 0) < 0 ? 1 : 0); }
";

const SIGN_ONLY_SOURCE: &str = "
function f(a: i64): number { return a; }
export function got(): number { let x: number = -0.0; return (1 / x < 0 ? 1 : 0); }
";

const STATIC_FIELD_SOURCE: &str = "
let x: i64 = 5;
class C { static v: number = (x = 7); }
export function got(): number { return x; }
";

#[test]
fn a_class_field_initializer_write_reaches_the_integrality_analysis() {
    for (label, body, node) in [
        (
            "rd87_field_init_number_fraction",
            "let x: number = 5; x = 6; class C { v: number = (x = 2.5); } new C(); return f(x);",
            "2.5",
        ),
        (
            "rd87_field_init_declared_i64_fraction",
            "let x: i64 = 5; class C { v: number = (x = 2.5); } new C(); return f(x);",
            "2.5",
        ),
        (
            "rd87_field_init_inherited_fraction",
            "let x: number = 5; x = 6; class B { v: number = (x = 2.5); } \
             class C extends B { w: number = 1; } new C(); return f(x);",
            "2.5",
        ),
        (
            "rd87_field_init_closure_write",
            "let x: number = 5; x = 6; const set = (): number => (x = 2.5); \
             class C { v: number = set(); } new C(); return f(x);",
            "2.5",
        ),
        (
            "rd87_field_init_nested_function_write",
            "let x: number = 5; x = 6; function set(): number { x = 2.5; return 0; } \
             class C { v: number = set(); } new C(); return f(x);",
            "2.5",
        ),
    ] {
        assert_refused_with_node(label, &program("", body), node, "E0518");
    }
    for (label, body, node) in [
        (
            "rd87_field_init_number_integral",
            "let x: number = 5; x = 6; class C { v: number = (x = 7); } new C(); return f(x);",
            "7",
        ),
        (
            "rd87_field_init_declared_i64_integral",
            "let x: i64 = 5; class C { v: number = (x = 7); } new C(); return f(x);",
            "7",
        ),
        (
            "rd87_field_init_inherited_integral",
            "let x: number = 5; x = 6; class B { v: number = (x = 7); } \
             class C extends B { w: number = 1; } new C(); return f(x);",
            "7",
        ),
        (
            "rd87_field_init_integral_assignment",
            "let x: number = 5; x = 6; return f(x);",
            "6",
        ),
        (
            "rd87_field_init_inferred_fraction_returns",
            "let x = 0; class C { v: number = (x = 2.5); } new C(); return x;",
            "2.5",
        ),
    ] {
        assert_matches_node(label, &program("", body), node);
    }
}

#[test]
fn a_static_field_initializer_keeps_its_own_refusal_path() {
    assert_refused_with_node(
        "rd87_static_field_local_capture",
        &program(
            "",
            "let x: number = 5; class C { static v: number = (x = 2.5); } \
             new C(); return f(x);",
        ),
        "2.5",
        "E0419",
    );
    let label = "rd87_static_field_top_level_integral";
    let node = node_prints(label, STATIC_FIELD_SOURCE);
    assert_eq!(
        node, "7",
        "{label}: the node oracle must produce the fixture's documented value"
    );
    let rust = emitted(label, STATIC_FIELD_SOURCE);
    check_generated_crate(label, &rust);
    let stdout = run_generated_crate(label, &rust, &init_sync_main(label));
    assert_eq!(
        stdout.trim(),
        node,
        "{label}: the generated crate must print what node --experimental-strip-types prints; \
         rust:\n{rust}"
    );
}

#[test]
fn a_negated_value_is_range_checked_at_the_integer_boundary() {
    let compare = "function g(a: i64): number { return a === 9223372036854775806 ? 1 : 0; }";
    for (label, declarations, body, node) in [
        (
            "rd87_negated_float_i64_min",
            compare,
            "return g(-(-9223372036854775808.0));",
            "1",
        ),
        (
            "rd87_negated_integral_i64_min",
            compare,
            "return g(-(-9223372036854775808));",
            "1",
        ),
        (
            "rd87_negated_local_i64_min",
            compare,
            "let y: number = -9223372036854775808; let x: number = 5; \
             x = -y; return g(x);",
            "1",
        ),
        (
            "rd87_negated_local_i32_boundary",
            "function h(a: i32): number { return a; }",
            "let y: number = -9223372036854775808.0; let x: number = 5; \
             x = -y; return h(x);",
            "9223372036854776000",
        ),
        (
            "rd87_negated_local_direct",
            "",
            "let y: number = -9223372036854775808; return f(-y);",
            "9223372036854776000",
        ),
    ] {
        assert_refused_with_node(label, &program(declarations, body), node, "E0518");
    }
    for (label, body, node) in [
        ("rd87_negated_literal", "return f(-5);", "-5"),
        ("rd87_negated_negated_literal", "return f(-(-5));", "5"),
        (
            "rd87_negated_local_in_range",
            "let y: number = 5; return f(-y);",
            "-5",
        ),
        (
            "rd87_negated_i64_max",
            "return f(-9223372036854775807);",
            "-9223372036854776000",
        ),
        (
            "rd87_negated_i64_min",
            "return f(-9223372036854775808);",
            "-9223372036854776000",
        ),
    ] {
        assert_matches_node(label, &program("", body), node);
    }
}

#[test]
fn a_negative_zero_is_refused_at_the_integer_boundary() {
    for (label, body, node) in [
        (
            "rd87_negative_zero_assigned",
            "let x: number = 5; x = -0.0; return (1 / f(x) < 0 ? 1 : 0);",
            "1",
        ),
        (
            "rd87_negative_zero_direct",
            "return (1 / f(-0.0) < 0 ? 1 : 0);",
            "1",
        ),
        (
            "rd87_negative_zero_inferred",
            "let x = 0; x = -0.0; return (1 / f(x) < 0 ? 1 : 0);",
            "1",
        ),
        (
            "rd87_negative_zero_integer_spelling",
            "return (1 / f(-0) < 0 ? 1 : 0);",
            "1",
        ),
    ] {
        assert_refused_with_node(label, &program("", body), node, "E0518");
    }
    assert_matches_node(
        "rd87_positive_zero",
        &program("", "return (1 / f(0.0) < 0 ? 1 : 0);"),
        "0",
    );
    assert_matches_node("rd87_negative_zero_plus_zero", COMPARE_SOURCE, "0");
    assert_matches_node("rd87_negative_zero_number_place", SIGN_ONLY_SOURCE, "1");
}

#[test]
fn a_nullish_coalesce_lhs_takes_the_right_hand_type() {
    for (label, body, node) in [
        (
            "rd87_coalesce_undefined_optional",
            "let maybe: number | null = 1; return f(undefined ?? maybe);",
            "1",
        ),
        (
            "rd87_coalesce_undefined_null",
            "return f(undefined ?? null);",
            "null",
        ),
        (
            "rd87_coalesce_null_optional",
            "let maybe: number | null = 1; return f(null ?? maybe);",
            "1",
        ),
    ] {
        assert_refused_with_node(label, &program("", body), node, "P0018");
    }
    for (label, body, node) in [
        (
            "rd87_coalesce_undefined_number",
            "let maybe: number = 1; return f(undefined ?? maybe);",
            "1",
        ),
        (
            "rd87_coalesce_undefined_literal",
            "return f(undefined ?? 5);",
            "5",
        ),
        ("rd87_coalesce_null_literal", "return f(null ?? 5);", "5"),
        (
            "rd87_coalesce_null_number",
            "let maybe: number = 1; return f(null ?? maybe);",
            "1",
        ),
    ] {
        assert_matches_node(label, &program("", body), node);
    }
}
