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

fn node_stdout(label: &str, source: &str) -> std::process::Output {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_fx_rv11n_{}_{}_{}",
        std::process::id(),
        label,
        counter
    ));
    std::fs::create_dir(&dir).expect("create the node fixture directory exclusively");
    let file = dir.join("fixture.ts");
    std::fs::write(&file, format!("{source}\nconsole.log(String(got()));\n"))
        .expect("write the node fixture");
    let output = std::process::Command::new("node")
        .arg("--experimental-strip-types")
        .arg(&file)
        .output()
        .expect("run node --experimental-strip-types");
    let _ = std::fs::remove_dir_all(&dir);
    output
}

fn node_text(label: &str, source: &str) -> String {
    let output = node_stdout(label, source);
    assert!(
        output.status.success(),
        "{label}: node --experimental-strip-types must run the fixture;\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn node_number(label: &str, source: &str) -> f64 {
    let printed = node_text(label, source);
    printed.parse::<f64>().unwrap_or_else(|_| {
        panic!("{label}: node must print a number for `got()`; got {printed:?}")
    })
}

fn error_message(out: &DriverOutput, code: &str, label: &str) -> String {
    out.diagnostics
        .errors()
        .find(|diagnostic| diagnostic.code.as_str() == code)
        .unwrap_or_else(|| {
            panic!(
                "{label}: expected a {code} error; got {:?}",
                out.diagnostics
            )
        })
        .message
        .clone()
}

fn generated_main(package: &str, expected: f64) -> String {
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\n\
         struct NoHost;\nimpl Host for NoHost {{}}\n\n\
         fn main() {{\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    \
         assert_eq!({package}::got(&ctx), {expected:?});\n}}\n"
    )
}

fn assert_refused_with_node_text(label: &str, source: &str, expected_text: &str) {
    assert_eq!(
        node_text(label, source),
        expected_text,
        "{label}: node --experimental-strip-types must print {expected_text:?}"
    );
    let out = compile(source);
    let message = error_message(&out, "P0018", label);
    assert!(
        message.contains("is asserted to a type that cannot hold"),
        "{label}: the refusal must explain that the assertion is erased and the nullish value \
         stays; got: {message}"
    );
    assert!(
        out.rust_source.is_none(),
        "{label}: a refused source must not emit rust; got:\n{}",
        out.rust_source.unwrap_or_default()
    );
}

fn assert_accepted_matches_node(label: &str, source: &str, expected: f64) {
    assert_eq!(
        node_number(label, source),
        expected,
        "{label}: node --experimental-strip-types must print {expected}"
    );
    let out = compile(source);
    assert!(
        !out.has_errors(),
        "{label}: the AOT compiler must keep accepting this source; got {:?}",
        out.diagnostics
    );
    let rust = out.rust_source.expect("an accepted source must emit rust");
    let _ = run_generated_crate(label, &rust, &generated_main(label, expected));
}

const LOCAL_ASSIGNMENT: &str = "export function got(): number { \
     let x: number = 0; x = null as number; return x; }";

const ARGUMENT: &str = "function h(v: number): number { return v; } \
     export function got(): number { return h(null as number); }";

const DEFAULT_PARAMETER_ARGUMENT: &str = "function h(v: number = 5): number { return v; } \
     export function got(): number { return h(null as number); }";

const ACCESSOR_ASSIGNMENT: &str = "class C { private _v: number = 0; set v(x: number) { this._v = x; } \
     get v(): number { return this._v; } } \
     export function got(): number { const c = new C(); c.v = null as number; return c.v; }";

const NULLABLE_ARGUMENT: &str = "function h(v: number | null): number { return v === null ? 1 : 2; } \
     export function got(): number { return h(null as number); }";

const NULLABLE_TARGET_ARGUMENT: &str = "function h(v: number | null): number { return v === null ? 1 : 2; } \
     export function got(): number { return h(null as number | null); }";

const UNDEFINED_TARGET_ARGUMENT: &str = "function h(v: number | undefined): number { return v === undefined ? 1 : 2; } \
     export function got(): number { return h(undefined as number | undefined); }";

const NARROWED_NON_NULL_ASSIGNMENT: &str = "function g(z: number | null): number { \
     let x: number = 0; if (z !== null) { x = z!; } return x; } \
     export function got(): number { return g(5); }";

const NARROWED_ASSERTION_ASSIGNMENT: &str = "function g(z: number | null): number { \
     let x: number | null = 7; if (z !== null) { x = z as number; } return x ?? 9; } \
     export function got(): number { return g(3) * 100 + g(null); }";

const NULLISH_ARGUMENT: &str = "function h(v: number | null): number { return v ?? 0; } \
     export function got(): number { return h(null as number); }";

const NULLISH_TARGET_ARGUMENT: &str = "function h(v: number | null): number { return v ?? 0; } \
     export function got(): number { return h(null as number | null); }";

const NULLISH_UNDEFINED_TARGET_ARGUMENT: &str = "function h(v: number | undefined): number { return v ?? 0; } \
     export function got(): number { return h(undefined as number | undefined); }";

const NULLISH_NARROWED_ASSERTION_ASSIGNMENT: &str = "function g(z: number | null): number { \
     let x: number | null = 0; x = z as number; return x ?? 5; } \
     export function got(): number { return g(5); }";

#[test]
fn a_null_assertion_written_to_a_non_optional_local_is_refused() {
    assert_refused_with_node_text("rv11n_local_assignment", LOCAL_ASSIGNMENT, "null");
}

#[test]
fn a_null_assertion_passed_to_a_non_optional_parameter_is_refused() {
    assert_refused_with_node_text("rv11n_argument", ARGUMENT, "null");
    assert_refused_with_node_text(
        "rv11n_default_parameter_argument",
        DEFAULT_PARAMETER_ARGUMENT,
        "null",
    );
}

#[test]
fn a_null_assertion_written_through_a_setter_is_refused() {
    assert_refused_with_node_text("rv11n_accessor_assignment", ACCESSOR_ASSIGNMENT, "null");
}

#[test]
fn a_null_assertion_written_to_a_nullable_target_stays_accepted() {
    for (label, source, expected) in [
        ("rv11n_nullable_argument", NULLABLE_ARGUMENT, 1.0),
        (
            "rv11n_nullable_target_argument",
            NULLABLE_TARGET_ARGUMENT,
            1.0,
        ),
        (
            "rv11n_undefined_target_argument",
            UNDEFINED_TARGET_ARGUMENT,
            1.0,
        ),
    ] {
        assert_accepted_matches_node(label, source, expected);
    }
}

#[test]
fn an_assertion_on_a_narrowed_local_stays_accepted() {
    assert_accepted_matches_node(
        "rv11n_narrowed_non_null_assignment",
        NARROWED_NON_NULL_ASSIGNMENT,
        5.0,
    );
    assert_accepted_matches_node(
        "rv11n_narrowed_assertion_assignment",
        NARROWED_ASSERTION_ASSIGNMENT,
        307.0,
    );
}

#[test]
fn a_nullish_coalescing_read_of_a_nullable_target_stays_accepted() {
    for (label, source, expected) in [
        ("rv11n_nullish_argument", NULLISH_ARGUMENT, 0.0),
        (
            "rv11n_nullish_target_argument",
            NULLISH_TARGET_ARGUMENT,
            0.0,
        ),
        (
            "rv11n_nullish_undefined_target_argument",
            NULLISH_UNDEFINED_TARGET_ARGUMENT,
            0.0,
        ),
    ] {
        assert_accepted_matches_node(label, source, expected);
    }
    assert_accepted_matches_node(
        "rv11n_nullish_narrowed_assertion_assignment",
        NULLISH_NARROWED_ASSERTION_ASSIGNMENT,
        5.0,
    );
}
