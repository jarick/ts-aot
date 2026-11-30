use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};
use ts_aot_test_support::run_generated_crate;

const PLAIN_CLASSES: &str = "class A { v: number = 0; self(): A { this.v = 5; return this; } } \
     class B extends A { m(): A { return super.self(); } } ";

const HEADER: &str = "class A { v: number = 0; self(): A { this.v = 5; return this; } } \
     class B extends A { m(): A { return super.self(); } } \
     function takeB(x: B): number { return x.v; } \
     function takeA(x: A): number { return x.v; } ";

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

fn node_number(label: &str, source: &str, expression: &str) -> f64 {
    let dir =
        std::env::temp_dir().join(format!("ts_aot_fx_ternary_{}_{label}", std::process::id()));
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

fn assert_refused_with_e0514(label: &str, expected_errors: usize, source: &str) {
    let out = compile(source);
    let errors: Vec<_> = out.diagnostics.errors().collect();
    assert_eq!(
        errors.len(),
        expected_errors,
        "`{label}` must report exactly {expected_errors} E0514 diagnostics; got {:?}",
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
        "no Rust may be emitted for `{label}`; got:\n{:?}",
        out.rust_source
    );
}

#[test]
fn a_ternary_binding_in_a_subclass_slot_is_refused() {
    assert_refused_with_e0514(
        "ternary binding",
        2,
        &format!(
            "{HEADER}export function got(): number {{ const b = new B(); const c = true; \
             const x: B = c ? b.m() : b.m(); return x.v; }}"
        ),
    );
}

#[test]
fn a_ternary_argument_in_a_subclass_slot_is_refused() {
    assert_refused_with_e0514(
        "ternary argument",
        2,
        &format!(
            "{HEADER}export function got(): number {{ const b = new B(); const c = true; \
             return takeB(c ? b.m() : b.m()); }}"
        ),
    );
}

#[test]
fn a_ternary_array_element_in_a_subclass_slot_is_refused() {
    assert_refused_with_e0514(
        "ternary array element",
        2,
        &format!(
            "{HEADER}export function got(): number {{ const b = new B(); const c = true; \
             const xs: B[] = [c ? b.m() : b.m()]; return xs[0].v; }}"
        ),
    );
}

#[test]
fn a_ternary_return_in_a_subclass_slot_is_refused() {
    assert_refused_with_e0514(
        "ternary return",
        2,
        &format!(
            "{HEADER}const b = new B(); \
             function f(c: boolean): B {{ return c ? b.m() : b.m(); }} \
             export function got(): number {{ return f(true).v; }}"
        ),
    );
}

#[test]
fn a_nested_ternary_in_a_subclass_slot_is_refused() {
    assert_refused_with_e0514(
        "nested ternary",
        3,
        &format!(
            "{HEADER}export function got(): number {{ const b = new B(); const c = true; \
             const d = false; const x: B = c ? (d ? b.m() : b.m()) : b.m(); return x.v; }}"
        ),
    );
}

#[test]
fn a_ternary_in_a_parent_typed_slot_is_refused() {
    assert_refused_with_e0514(
        "parent ternary binding",
        2,
        &format!(
            "{PLAIN_CLASSES}export function got(): number {{ const b = new B(); const c = true; \
             const a: A = c ? b.m() : b.m(); return a.v; }}"
        ),
    );
    assert_refused_with_e0514(
        "parent ternary argument",
        2,
        &format!(
            "{HEADER}export function got(): number {{ const b = new B(); const c = true; \
             return takeA(c ? b.m() : b.m()); }}"
        ),
    );
    assert_refused_with_e0514(
        "parent ternary return",
        2,
        &format!(
            "{HEADER}const b = new B(); \
             function f(c: boolean): A {{ return c ? b.m() : b.m(); }} \
             export function got(): number {{ return f(true).v; }}"
        ),
    );
}

#[test]
fn a_ternary_assignment_value_is_refused() {
    assert_refused_with_e0514(
        "ternary assignment",
        2,
        &format!(
            "{PLAIN_CLASSES}export function got(): number {{ const b = new B(); const c = true; \
             const z: B = new B(); z = c ? b.m() : b.m(); return z.v; }}"
        ),
    );
}

#[test]
fn an_honest_parent_typed_ternary_still_returns_the_node_value() {
    let source = "class A { v: number = 0; } \
         class B extends A { make(): A { return new A(); } } \
         export function got(): number { const b = new B(); const c = true; \
         const a: A = c ? b.make() : b.make(); a.v = 3; return a.v; }";
    assert_matches_node("honest_parent", "fx_ternary_honest_parent", source);
}

#[test]
fn a_subclass_typed_ternary_of_an_honest_subclass_method_returns_the_node_value() {
    let source = "class A { v: number = 0; } \
         class B extends A { me(): B { this.v = 4; return this; } } \
         export function got(): number { const b = new B(); const c = true; \
         const x: B = c ? b.me() : b.me(); return x.v; }";
    assert_matches_node("honest_subclass", "fx_ternary_honest_subclass", source);
}
