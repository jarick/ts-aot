use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};
use ts_aot_test_support::{check_generated_crate, run_generated_crate};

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

fn node_prints(label: &str, source: &str) -> String {
    let dir = std::env::temp_dir().join(format!("ts_aot_fx_never_{}_{label}", std::process::id()));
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
    assert!(
        output.status.success(),
        "node --experimental-strip-types must run the fixture;\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn node_number(label: &str, source: &str) -> f64 {
    let printed = node_prints(label, source);
    printed.parse::<f64>().unwrap_or_else(|_| {
        panic!("node --experimental-strip-types must print a number for `got()`; got:\n{printed}")
    })
}

fn assert_runs_to_number(label: &str, package: &str, source: &str, expected: f64) {
    let printed = node_number(label, source);
    assert_eq!(
        printed, expected,
        "{label}: node --experimental-strip-types must print {expected}"
    );
    let out = compile(source);
    assert!(
        !out.has_errors(),
        "{label}: node prints {expected} here, but the compiler refuses the throw-only closure: {:?}",
        out.diagnostics
    );
    let rust = out
        .rust_source
        .expect("emit-rust must populate rust_source");
    check_generated_crate(package, &rust);
    let main = format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\n\
         struct NoHost;\nimpl Host for NoHost {{}}\n\n\
         fn main() {{\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    \
         assert_eq!({package}::got(&ctx), {expected:?}_f64, \"{label} must produce the value node \
         --experimental-strip-types produces\");\n    println!(\"ok\");\n}}\n"
    );
    let stdout = run_generated_crate(package, &rust, &main);
    assert!(stdout.contains("ok"), "got stdout:\n{stdout}");
}

fn assert_runs_to_undefined(label: &str, package: &str, source: &str) {
    let printed = node_prints(label, source);
    assert_eq!(printed, "undefined", "{label}: node must complete normally");
    let out = compile(source);
    assert!(
        !out.has_errors(),
        "{label}: node completes normally here, but the compiler refuses it: {:?}",
        out.diagnostics
    );
    let rust = out
        .rust_source
        .expect("emit-rust must populate rust_source");
    check_generated_crate(package, &rust);
    let main = format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\n\
         struct NoHost;\nimpl Host for NoHost {{}}\n\n\
         fn main() {{\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    \
         assert!({package}::got(&ctx).is_none(), \"{label} must complete normally\");\n    \
         println!(\"ok\");\n}}\n"
    );
    let stdout = run_generated_crate(package, &rust, &main);
    assert!(stdout.contains("ok"), "got stdout:\n{stdout}");
}

fn assert_refused(label: &str, source: &str, code: &str) {
    let out = compile(source);
    assert!(
        out.diagnostics.errors().any(|d| d.code.as_str() == code),
        "{label}: expected a {code} refusal; got {:?}",
        out.diagnostics
    );
    assert!(
        out.rust_source.is_none(),
        "{label}: no Rust may be emitted for a refused program; got:\n{:?}",
        out.rust_source
    );
}

const LOCAL_SLOT: &str = "export function got(): number { \
     const g: () => number = () => { throw 1; }; \
     try { return g(); } catch { return 42; } }";

const ARGUMENT_SLOT: &str = "function apply(f: () => number): number { return f(); } \
     export function got(): number { \
     try { return apply(() => { throw 1; }); } catch { return 42; } }";

const RETURN_SLOT: &str = "function mk(): () => number { return () => { throw 1; }; } \
     export function got(): number { try { return mk()(); } catch { return 42; } }";

const ARRAY_ELEMENT: &str = "export function got(): number { \
     const xs: (() => number)[] = [() => { throw 1; }]; \
     try { return xs[0](); } catch { return 42; } }";

const PROMISE_SLOT: &str = "export function got(): number { \
     const g: () => Promise<number> = () => { throw 1; }; \
     try { g(); } catch { return 42; } return 7; }";

const VOID_SLOT: &str = "export function got(): number { \
     const g: () => void = () => { throw 1; }; \
     try { g(); } catch { return 42; } return 7; }";

const ANNOTATED_SLOT: &str = "export function got(): number { \
     const g: () => number = (): number => { throw 1; }; \
     try { return g(); } catch { return 42; } }";

const CAUGHT_IN_BODY_OPTIONAL_SLOT: &str = "export function got(): number | undefined { \
     const g: () => number | undefined = () => { try { throw 1; } catch { } }; return g(); }";

const CAUGHT_IN_BODY_NUMBER_SLOT: &str = "export function got(): number { \
     const g: () => number = () => { try { throw 1; } catch { } }; return g(); }";

const THROWING_BRANCH: &str = "export function got(): number { \
     const c: boolean = false; \
     const g: () => number = () => { if (c) { throw 1; } return 5; }; return g(); }";

const FIELD_INITIALIZER: &str = "class A { f: () => number = () => { throw 1; }; } \
     export function got(): number { \
     const a = new A(); try { return a.f(); } catch { return 42; } }";

const NEVER_ANNOTATION: &str = "export function got(): number { \
     const g: () => number = (): never => { throw 1; }; \
     try { return g(); } catch { return 42; } }";

#[test]
fn a_throw_only_arrow_in_a_local_slot_runs_to_the_caught_node_value() {
    assert_runs_to_number("local_slot", "fx_never_local", LOCAL_SLOT, 42.0);
}

#[test]
fn a_throw_only_arrow_in_an_argument_slot_runs_to_the_caught_node_value() {
    assert_runs_to_number("argument_slot", "fx_never_argument", ARGUMENT_SLOT, 42.0);
}

#[test]
fn a_throw_only_arrow_at_a_return_runs_to_the_caught_node_value() {
    assert_runs_to_number("return_slot", "fx_never_return", RETURN_SLOT, 42.0);
}

#[test]
fn a_throw_only_arrow_as_an_array_element_runs_to_the_caught_node_value() {
    assert_runs_to_number("array_element", "fx_never_array", ARRAY_ELEMENT, 42.0);
}

#[test]
fn a_throw_only_arrow_in_a_promise_slot_runs_to_the_caught_node_value() {
    assert_runs_to_number("promise_slot", "fx_never_promise", PROMISE_SLOT, 42.0);
}

#[test]
fn a_throw_only_arrow_whose_declared_return_is_void_runs_to_the_caught_node_value() {
    assert_runs_to_number("void_slot", "fx_never_void", VOID_SLOT, 42.0);
}

#[test]
fn an_annotated_throw_only_arrow_keeps_running_to_the_caught_node_value() {
    assert_runs_to_number("annotated_slot", "fx_never_annotated", ANNOTATED_SLOT, 42.0);
}

#[test]
fn an_arrow_that_catches_its_own_throw_completes_normally() {
    assert_runs_to_undefined(
        "caught_in_body_optional",
        "fx_never_caught_optional",
        CAUGHT_IN_BODY_OPTIONAL_SLOT,
    );
}

#[test]
fn an_arrow_that_catches_its_own_throw_is_still_refused_in_a_number_slot() {
    assert_eq!(
        node_prints("caught_in_body_number", CAUGHT_IN_BODY_NUMBER_SLOT),
        "undefined",
        "the body catches its own throw, so node completes it normally with undefined"
    );
    assert_refused("caught_in_body_number", CAUGHT_IN_BODY_NUMBER_SLOT, "E0422");
}

#[test]
fn an_arrow_with_a_throwing_branch_and_a_return_keeps_running_to_the_node_value() {
    assert_runs_to_number("throwing_branch", "fx_never_branch", THROWING_BRANCH, 5.0);
}

#[test]
fn a_throw_only_arrow_in_a_field_initializer_is_refused_by_the_field_init_rule() {
    assert_refused("field_initializer", FIELD_INITIALIZER, "E0416");
}

#[test]
fn a_never_annotated_arrow_is_still_refused_by_the_never_annotation_rule() {
    assert_refused("never_annotation", NEVER_ANNOTATION, "E0401");
}
