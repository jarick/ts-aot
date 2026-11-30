use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};
use ts_aot_test_support::run_generated_crate;

const HEADER: &str = "class A { v: number = 0; self(): A { this.v = 5; return this; } } \
     class B extends A { m(): A { return super.self(); } } ";

const HONEST: &str = "class A { v: number = 0; self(): A { this.v = 5; return this; } } \
     class B extends A { make(): A { return new A(); } me(): B { this.v = 4; return this; } } ";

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

fn receiver_message(name: &str) -> String {
    format!(
        "the method `{name}` returns its receiver, and the generated Rust gives it the subclass \
         type, but this position requires a different type; a subclass and its parent are distinct \
         structs in this AOT target, so the value cannot be used here; bind the result with the \
         subclass type or avoid the receiver-returning method in this position"
    )
}

fn assert_refused_with_e0514(label: &str, expected_errors: usize, source: &str) {
    let out = compile(source);
    let errors: Vec<_> = out.diagnostics.errors().collect();
    assert_eq!(
        errors.len(),
        expected_errors,
        "`{label}` must be refused with {expected_errors} E0514 diagnostics; before the fix the \
         compiler accepted this shape and the emitted crate failed rustc with E0308 \
         mismatched-type errors on the ternary temp; got {:?}",
        out.diagnostics
    );
    for diagnostic in &errors {
        assert_eq!(
            diagnostic.code.as_str(),
            "E0514",
            "`{label}` must report E0514; got {:?}",
            out.diagnostics
        );
        assert_eq!(
            diagnostic.message,
            receiver_message("m"),
            "`{label}` must report the receiver diagnostic; got {:?}",
            out.diagnostics
        );
    }
    assert!(
        out.rust_source.is_none(),
        "no Rust may be emitted for `{label}`, because before the fix the emitted crate did not \
         build; got:\n{:?}",
        out.rust_source
    );
}

fn node_number(label: &str, source: &str, expression: &str) -> f64 {
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_fx_ternary_stmt_{}_{label}",
        std::process::id()
    ));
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

#[test]
fn a_ternary_statement_is_refused_with_e0514() {
    assert_refused_with_e0514(
        "ternary statement",
        2,
        &format!(
            "{HEADER}export function got(): number {{ const c = true; const b = new B(); \
             c ? b.m() : b.m(); return b.m().v; }}"
        ),
    );
}

#[test]
fn a_nested_ternary_statement_is_refused_with_e0514() {
    assert_refused_with_e0514(
        "nested ternary statement",
        3,
        &format!(
            "{HEADER}export function got(): number {{ const c = true; const d = false; \
             const b = new B(); c ? (d ? b.m() : b.m()) : b.m(); return b.m().v; }}"
        ),
    );
}

#[test]
fn a_ternary_statement_inside_a_closure_is_refused_with_e0514() {
    assert_refused_with_e0514(
        "ternary statement in a closure",
        2,
        &format!(
            "{HEADER}export function got(): number {{ const c = true; const b = new B(); \
             const f = (): void => {{ c ? b.m() : b.m(); }}; f(); return 7; }}"
        ),
    );
}

#[test]
fn a_ternary_statement_inside_a_loop_is_refused_with_e0514() {
    assert_refused_with_e0514(
        "ternary statement in a loop",
        2,
        &format!(
            "{HEADER}export function got(): number {{ const c = true; const b = new B(); \
             let i = 0; while (i < 1) {{ i++; c ? b.m() : b.m(); }} return 7; }}"
        ),
    );
}

#[test]
fn a_ternary_statement_inside_a_try_block_is_refused_with_e0514() {
    assert_refused_with_e0514(
        "ternary statement in a try block",
        2,
        &format!(
            "{HEADER}export function got(): number {{ const c = true; const b = new B(); \
             try {{ c ? b.m() : b.m(); }} catch (e) {{ }} return 7; }}"
        ),
    );
}

#[test]
fn a_ternary_as_the_whole_body_of_an_arrow_is_refused_with_e0514() {
    assert_refused_with_e0514(
        "ternary arrow body",
        2,
        &format!(
            "{HEADER}export function got(): number {{ const c = true; const b = new B(); \
             const f = () => (c ? b.m() : b.m()); f(); return 7; }}"
        ),
    );
    assert_refused_with_e0514(
        "void ternary arrow body",
        2,
        &format!(
            "{HEADER}export function got(): number {{ const c = true; const b = new B(); \
             const f = (): void => c ? b.m() : b.m(); f(); return 7; }}"
        ),
    );
}

#[test]
fn a_ternary_as_a_switch_scrutinee_is_refused_with_e0514() {
    assert_refused_with_e0514(
        "ternary switch scrutinee",
        2,
        &format!(
            "{HEADER}export function got(): number {{ const c = true; const b = new B(); \
             switch (c ? b.m() : b.m()) {{ default: break; }} return 7; }}"
        ),
    );
}

#[test]
fn a_plain_receiver_call_statement_still_builds_and_returns_the_node_value() {
    let source = format!(
        "{HEADER}export function got(): number {{ const b = new B(); b.m(); return b.v; }}"
    );
    assert_matches_node(
        "plain_call_statement",
        "fx_ternary_stmt_plain_call",
        &source,
    );
}

#[test]
fn a_discarded_honest_parent_ternary_still_builds_and_returns_the_node_value() {
    let source = format!(
        "{HONEST}export function got(): number {{ const c = true; const b = new B(); \
         c ? b.make() : b.make(); return 7; }}"
    );
    assert_matches_node(
        "discarded_honest_parent",
        "fx_ternary_stmt_honest_parent",
        &source,
    );
}

#[test]
fn a_discarded_honest_subclass_ternary_still_builds_and_returns_the_node_value() {
    let source = format!(
        "{HONEST}export function got(): number {{ const c = true; const b = new B(); \
         c ? b.me() : b.me(); return 7; }}"
    );
    assert_matches_node(
        "discarded_honest_subclass",
        "fx_ternary_stmt_honest_subclass",
        &source,
    );
}

#[test]
fn an_honest_ternary_as_a_switch_scrutinee_still_builds_and_returns_the_node_value() {
    let source = format!(
        "{HEADER}export function got(): number {{ const c = true; \
         switch (c ? 1 : 2) {{ case 1: break; default: break; }} return 7; }}"
    );
    assert_matches_node(
        "honest_switch_scrutinee",
        "fx_ternary_stmt_honest_switch",
        &source,
    );
}
