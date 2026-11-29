use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};
use ts_aot_test_support::run_generated_crate;

const RECEIVER_CLASSES: &str = "class A { v: number = 0; self(): A { this.v = 5; return this; } } \
     class B extends A { m(): A { return super.self(); } } ";

const SHADOWED_RECEIVER_CLASSES: &str = "class A { v: number = 0; self(): A { this.v = 5; return this; } } \
     class B extends A { __super_1_A_self(): number { return 9; } \
     m(): A { return super.self(); } } ";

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

fn node_number(label: &str, source: &str, expression: &str) -> f64 {
    let dir = std::env::temp_dir().join(format!("ts_aot_rv7_lower_{}_{label}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create the node fixture directory");
    let file = dir.join("fixture.ts");
    std::fs::write(&file, format!("{source}\nconsole.log({expression});\n"))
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
    let printed = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    printed.parse::<f64>().unwrap_or_else(|_| {
        panic!(
            "node --experimental-strip-types must print a number for `{expression}`; got:\n{printed}"
        )
    })
}

fn assert_matches_node(label: &str, package: &str, source: &str) {
    let expected = node_number(label, source, "got()");
    let out = compile(source);
    assert!(
        !out.has_errors(),
        "`{label}` must be accepted; got {:?}",
        out.diagnostics
    );
    let rust = out
        .rust_source
        .expect("emit-rust must populate rust_source");
    let main = format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\n\
         struct NoHost;\nimpl Host for NoHost {{}}\n\n\
         fn main() {{\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    \
         let value = {package}::got(&ctx);\n    \
         assert_eq!(value, {expected:?}_f64, \"the generated crate must produce the value node \
         --experimental-strip-types produces for `{label}`\");\n    println!(\"ok\");\n}}\n"
    );
    let stdout = run_generated_crate(package, &rust, &main);
    assert!(stdout.contains("ok"), "got stdout:\n{stdout}");
}

fn assert_refused_with_e0514(label: &str, source: &str) {
    let out = compile(source);
    assert!(
        out.diagnostics
            .errors()
            .any(|diagnostic| diagnostic.code.as_str() == "E0514"
                && diagnostic.message.contains("returns its receiver")),
        "`{label}` must report E0514 mentioning the receiver; got {:?}",
        out.diagnostics
    );
    assert!(
        out.rust_source.is_none(),
        "no Rust may be emitted for `{label}`; got:\n{:?}",
        out.rust_source
    );
}

#[test]
fn an_optional_receiver_call_stores_the_subclass_result_in_a_subclass_optional_slot() {
    let source = format!(
        "{RECEIVER_CLASSES}export function got(): number {{ const x: B | null = new B(); \
         const y: B | undefined = x?.m(); if (y === undefined) {{ return 0; }} return y.v; }}"
    );
    assert_matches_node(
        "optional_receiver_subclass_slot",
        "rv7_optional_subclass",
        &source,
    );
}

#[test]
fn an_optional_receiver_call_in_a_parent_typed_optional_slot_is_refused() {
    assert_refused_with_e0514(
        "optional receiver parent slot",
        &format!(
            "{RECEIVER_CLASSES}export function got(): number {{ const x: B | null = new B(); \
             const a: A | undefined = x?.m(); return a === undefined ? 1 : 2; }}"
        ),
    );
}

#[test]
fn an_asserted_call_result_stores_into_a_subclass_slot() {
    let source = format!(
        "{RECEIVER_CLASSES}export function got(): number {{ const b: B = new B(); \
         let z: B = new B(); z = b.m() as B; return z.v; }}"
    );
    assert_matches_node("asserted_assignment", "rv7_asserted_assignment", &source);
}

#[test]
fn an_asserted_call_result_in_a_parent_slot_is_refused() {
    assert_refused_with_e0514(
        "asserted assignment into a parent slot",
        &format!(
            "{RECEIVER_CLASSES}export function got(): number {{ const b: B = new B(); \
             let z: A = new A(); z = b.m() as B; return z.v; }}"
        ),
    );
}

#[test]
fn an_unasserted_call_result_in_a_subclass_slot_is_refused() {
    assert_refused_with_e0514(
        "unasserted assignment into a subclass slot",
        &format!(
            "{RECEIVER_CLASSES}export function got(): number {{ const b: B = new B(); \
             let z: B = new B(); z = b.m(); return z.v; }}"
        ),
    );
}

#[test]
fn an_asserted_receiver_call_in_a_subclass_slot_is_refused() {
    assert_refused_with_e0514(
        "asserted receiver assignment into a subclass slot",
        &format!(
            "{RECEIVER_CLASSES}export function got(): number {{ const x: B = new B(); \
             let z: B = new B(); z = (x as B).m(); return z.v; }}"
        ),
    );
}

#[test]
fn an_assertion_to_the_subclass_in_a_subclass_binding_keeps_the_value() {
    let source = format!(
        "{RECEIVER_CLASSES}export function got(): number {{ const b: B = new B(); \
         const y: B = b.m() as B; return y.v; }}"
    );
    assert_matches_node(
        "assertion_subclass_binding",
        "rv7_assertion_subclass",
        &source,
    );
}

#[test]
fn an_assertion_to_the_subclass_in_a_parent_binding_is_refused() {
    assert_refused_with_e0514(
        "assertion into a parent binding",
        &format!(
            "{RECEIVER_CLASSES}export function got(): number {{ const b: B = new B(); \
             const z: A = b.m() as B; return z.v; }}"
        ),
    );
}

#[test]
fn a_shadowed_super_clone_return_keeps_the_subclass_result() {
    let source = format!(
        "{SHADOWED_RECEIVER_CLASSES}export function got(): number {{ const b = new B(); \
         const y: B = b.m(); return y.v; }}"
    );
    assert_matches_node("shadowed_super_return", "rv7_shadowed_super", &source);
}
