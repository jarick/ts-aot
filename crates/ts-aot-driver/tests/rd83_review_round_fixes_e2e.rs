use std::sync::atomic::{AtomicU64, Ordering};

use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};
use ts_aot_test_support::{check_generated_crate, run_generated_crate, run_generated_crate_output};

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
        "ts_aot_rd83_node_{}_{}_{}",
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

fn emitted(source: &str) -> String {
    let out = compile(source);
    assert!(
        !out.has_errors(),
        "the source must compile through the full pipeline; got {:?}",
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
    let rust = emitted(source);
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

fn generated_stdout(label: &str, source: &str) -> String {
    let rust = emitted(source);
    check_generated_crate(label, &rust);
    let output = run_generated_crate_output(label, &rust, &sync_main(label));
    assert!(
        output.status.success(),
        "{label}: the accepted source must build and run;\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

const UNCHANGED_INTEGRAL_NUMBER_LOCAL_ARGUMENT: &str = "
function* gen(x: number): Generator<number> { yield x; }
function f(a: i64): number { return a; }
export function got(): number { let n: i64 = 0; for (const v of gen(1.5)) { n = n + v; } let x: number = 2; return f(x); }
";

const INTEGRAL_LOCAL_ASSERTED_TO_NUMBER_ARGUMENT: &str = "
function* gen(x: number): Generator<number> { yield x; }
function f(a: i64): number { return a; }
export function got(): number { let n: i64 = 0; for (const v of gen(1.5)) { n = n + v; } let y: i64 = 7; return f(y as number); }
";

const ASSIGNED_INTEGRAL_LOCAL_ASSERTED_TO_NUMBER: &str = "
function* gen(x: number): Generator<number> { yield x; }
function f(a: i64): number { return a; }
export function got(): number { let n: i64 = 0; for (const v of gen(1.5)) { n = n + v; } let y: i64 = 7; y = 9; return f(y as number); }
";

const INTEGRAL_FIELD_ASSERTED_TO_NUMBER: &str = "
function* gen(x: number): Generator<number> { yield x; }
function f(a: i64): number { return a; }
class C { x: i64 = 7; }
export function got(): number { let n: i64 = 0; for (const v of gen(1.5)) { n = n + v; } const c = new C(); return f(c.x as number); }
";

const INTEGRAL_GLOBAL_ASSERTED_TO_NUMBER: &str = "
function* gen(x: number): Generator<number> { yield x; }
function f(a: i64): number { return a; }
let g: i64 = 7;
export function got(): number { let n: i64 = 0; for (const v of gen(1.5)) { n = n + v; } return f(g as number); }
";

const REASSIGNED_NUMBER_LOCAL_ARGUMENT: &str = "
function* gen(x: number): Generator<number> { yield x; }
function f(a: i64): number { return a; }
export function got(): number { let n: i64 = 0; for (const v of gen(1.5)) { n = n + v; } let x: number = 2; x = 2.5; return f(x); }
";

const NAN_SELF_DIFFERENCE_RETURN: &str = "
function* gen(x: number): Generator<number> { yield x; }
export function got(): number { let n: i64 = 0; for (const v of gen(0 / 0)) { n = n + v; } let z: i64 = n - n; return z; }
";

const NAN_ZERO_PRODUCT_RETURN: &str = "
function* gen(x: number): Generator<number> { yield x; }
export function got(): i64 { let n: i64 = 0; for (const v of gen(0 / 0)) { n = n + v; } return n * 0; }
";

const FINITE_SELF_DIFFERENCE_RETURN: &str = "
function* gen(x: number): Generator<number> { yield x; }
export function got(): number { let n: i64 = 0; for (const v of gen(1.5)) { n = n + v; } let z: i64 = n - n; return z; }
";

const FINITE_ZERO_PRODUCT_RETURN: &str = "
function* gen(x: number): Generator<number> { yield x; }
export function got(): i64 { let n: i64 = 0; for (const v of gen(1.5)) { n = n + v; } return n * 0; }
";

const COALESCE_LITERAL_WITH_NULL_ALIAS: &str = "
type A = null;
export function got(): number { let v: number | null = 3; let w = v ?? 5; return w; }
";

const GENERATOR_COALESCE_LITERAL_WITH_NULL_ALIAS: &str = "
type A = null;
function* gen(): Generator<number> { yield 1; }
export function got(): number { const g = gen(); const w = g.next().value ?? 5; return w; }
";

const FLOAT_CALL_ARGUMENT_WITHOUT_A_WIDENED_PLACE: &str = "
function f(a: i64): number { return a; }
export function got(): number { return f(2.5); }
";

#[test]
fn an_unchanged_integral_number_local_as_a_call_argument_is_accepted_where_a_widened_place_exists()
{
    let rust = assert_matches_node(
        "rd83_integral_number_local",
        UNCHANGED_INTEGRAL_NUMBER_LOCAL_ARGUMENT,
        "2",
    );
    let flat: String = rust.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        flat.contains("letx:f64=2.0"),
        "the width of the `number` local must not be rewritten; got:\n{rust}"
    );
}

#[test]
fn an_integral_local_asserted_to_number_is_accepted_where_a_widened_place_exists() {
    assert_matches_node(
        "rd83_integral_assertion",
        INTEGRAL_LOCAL_ASSERTED_TO_NUMBER_ARGUMENT,
        "7",
    );
}

#[test]
fn an_assigned_integral_local_asserted_to_number_is_accepted_where_a_widened_place_exists() {
    assert_matches_node(
        "rd83_assigned_integral_assertion",
        ASSIGNED_INTEGRAL_LOCAL_ASSERTED_TO_NUMBER,
        "9",
    );
}

#[test]
fn an_integral_field_asserted_to_number_is_accepted_where_a_widened_place_exists() {
    assert_matches_node(
        "rd83_integral_field_assertion",
        INTEGRAL_FIELD_ASSERTED_TO_NUMBER,
        "7",
    );
}

#[test]
fn an_integral_global_asserted_to_number_is_accepted_where_a_widened_place_exists() {
    assert_matches_node(
        "rd83_integral_global_assertion",
        INTEGRAL_GLOBAL_ASSERTED_TO_NUMBER,
        "7",
    );
}

#[test]
fn a_number_local_reassigned_a_fraction_is_refused_where_a_widened_place_exists() {
    assert_eq!(
        node_prints(
            "rd83_reassigned_local_node",
            REASSIGNED_NUMBER_LOCAL_ARGUMENT
        ),
        "2.5",
        "node keeps the fractional value written by the reassignment"
    );
    assert_refused(
        "rd83_reassigned_local",
        REASSIGNED_NUMBER_LOCAL_ARGUMENT,
        "E0518",
    );
}

#[test]
fn nan_self_difference_and_zero_product_are_refused_fail_closed() {
    for (label, source) in [
        ("rd83_nan_self_difference", NAN_SELF_DIFFERENCE_RETURN),
        ("rd83_nan_zero_product", NAN_ZERO_PRODUCT_RETURN),
    ] {
        assert_eq!(
            node_prints(label, source),
            "NaN",
            "{label}: node propagates `NaN` through the accumulator; `n - n` and `n * 0` are not \
             zero for a non-finite `n`"
        );
        assert_refused(label, source, "E0518");
    }
}

#[test]
fn finite_self_difference_and_zero_product_are_refused_fail_closed() {
    for (label, source) in [
        ("rd83_finite_self_difference", FINITE_SELF_DIFFERENCE_RETURN),
        ("rd83_finite_zero_product", FINITE_ZERO_PRODUCT_RETURN),
    ] {
        assert_eq!(
            node_prints(label, source),
            "0",
            "{label}: node reaches zero only because this accumulator is finite"
        );
        assert_refused(label, source, "E0518");
    }
}

#[test]
fn an_unrelated_null_type_alias_keeps_the_coalesce_fallback_kind() {
    assert_matches_node(
        "rd83_null_alias_coalesce",
        COALESCE_LITERAL_WITH_NULL_ALIAS,
        "3",
    );
}

#[test]
fn an_unrelated_null_type_alias_keeps_a_generator_result_coalesce_fallback() {
    assert_matches_node(
        "rd83_null_alias_generator_coalesce",
        GENERATOR_COALESCE_LITERAL_WITH_NULL_ALIAS,
        "1",
    );
}

#[test]
fn absence_guard_float_call_argument_without_a_widened_place_keeps_the_boundary_conversion() {
    assert_eq!(
        node_prints(
            "rd83_scope_float_call_node",
            FLOAT_CALL_ARGUMENT_WITHOUT_A_WIDENED_PLACE
        ),
        "2.5",
        "node keeps the fractional literal argument"
    );
    let stdout = generated_stdout(
        "rd83_scope_float_call",
        FLOAT_CALL_ARGUMENT_WITHOUT_A_WIDENED_PLACE,
    );
    assert_eq!(
        stdout, "2",
        "the call-argument refusal only runs in functions that contain a widened place, so this \
         program keeps the pre-existing `as i64` conversion; the refusal claim is scoped to \
         functions with a widened place, not to `f(2.5)` in general"
    );
}
