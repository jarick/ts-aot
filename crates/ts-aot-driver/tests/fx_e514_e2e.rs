use std::sync::atomic::{AtomicU64, Ordering};

use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};
use ts_aot_test_support::run_generated_crate;

static NODE_FIXTURE_COUNTER: AtomicU64 = AtomicU64::new(0);

struct NodeFixtureDirectory(std::path::PathBuf);

impl Drop for NodeFixtureDirectory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const HEADER: &str = "class A { v: number = 0; self(): A { this.v = 5; return this; } } \
     class B extends A { m(): A { return super.self(); } } \
     function takeB(x: B): number { return x.v; } \
     function takeA(x: A): number { return x.v; } \
     function g(x: number, y: B): number { return x + y.v; } ";

const PLAIN_CLASSES: &str = "class A { v: number = 0; self(): A { this.v = 5; return this; } } \
     class B extends A { m(): A { return super.self(); } } ";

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
    let counter = NODE_FIXTURE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_fx_e514_{}_{}_{}_{}",
        std::process::id(),
        label,
        counter,
        nanos
    ));
    std::fs::create_dir(&dir).expect("create the node fixture directory exclusively");
    let _directory = NodeFixtureDirectory(dir.clone());
    let file = dir.join("fixture.ts");
    std::fs::write(&file, format!("{source}\nconsole.log({expression});\n"))
        .expect("write the node fixture");
    let output = std::process::Command::new("node")
        .arg("--experimental-strip-types")
        .arg(&file)
        .output()
        .expect("run node --experimental-strip-types");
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
fn a_subclass_typed_argument_accepts_a_receiver_returning_method() {
    let source = format!(
        "{HEADER}export function got(): number {{ const b = new B(); return takeB(b.m()); }}"
    );
    assert_matches_node("argument", "fx_e514_argument", &source);
}

#[test]
fn a_subclass_typed_array_element_accepts_a_receiver_returning_method() {
    let source = format!(
        "{HEADER}export function got(): number {{ const b = new B(); \
         const xs: B[] = [b.m()]; return xs[0].v; }}"
    );
    assert_matches_node("array_element", "fx_e514_array_element", &source);
}

#[test]
fn a_void_statement_accepts_a_receiver_returning_method() {
    let source = format!(
        "{HEADER}export function got(): number {{ const b = new B(); void b.m(); return 7; }}"
    );
    assert_matches_node("void_statement", "fx_e514_void_statement", &source);
}

#[test]
fn a_closure_block_return_typed_by_the_subclass_accepts_a_receiver_returning_method() {
    let source = format!(
        "{HEADER}export function got(): number {{ const b = new B(); \
         const f = (): B => {{ return b.m(); }}; return f().v; }}"
    );
    assert_matches_node("closure_block", "fx_e514_closure_block", &source);
}

#[test]
fn a_closure_expression_body_typed_by_the_subclass_accepts_a_receiver_returning_method() {
    let source = format!(
        "{HEADER}export function got(): number {{ const b = new B(); \
         const f = (): B => b.m(); return f().v; }}"
    );
    assert_matches_node("closure_body", "fx_e514_closure_body", &source);
}

#[test]
fn a_subclass_typed_push_argument_accepts_a_receiver_returning_method() {
    let source = format!(
        "{HEADER}export function got(): number {{ const b = new B(); \
         const xs: B[] = []; xs.push(b.m()); return xs[0].v; }}"
    );
    assert_matches_node("push_argument", "fx_e514_push_argument", &source);
}

#[test]
fn a_later_argument_slot_typed_by_the_subclass_accepts_a_receiver_returning_method() {
    let source = format!(
        "{HEADER}export function got(): number {{ const b = new B(); return g(1, b.m()); }}"
    );
    assert_matches_node("second_argument", "fx_e514_second_argument", &source);
}

#[test]
fn a_subclass_typed_field_initializer_accepts_a_receiver_returning_method() {
    let source = format!(
        "{HEADER}class K {{ f: B = new B().m(); }} \
         export function got(): number {{ return new K().f.v; }}"
    );
    assert_matches_node("field_initializer", "fx_e514_field_initializer", &source);
}

#[test]
fn a_subclass_typed_sequence_tail_accepts_a_receiver_returning_method() {
    let source = format!(
        "{HEADER}export function got(): number {{ const b = new B(); \
         const s: B = (1, b.m()); return s.v; }}"
    );
    assert_matches_node("sequence_tail", "fx_e514_sequence_tail", &source);
}

#[test]
fn an_assignment_value_is_refused_even_when_the_target_is_typed_by_the_subclass() {
    assert_refused_with_e0514(
        "subclass assignment",
        &format!(
            "{PLAIN_CLASSES}export function got(): number {{ const b = new B(); \
             let z: B = new B(); z = b.m(); return z.v; }}"
        ),
    );
    assert_refused_with_e0514(
        "subclass module level initializer",
        &format!(
            "{PLAIN_CLASSES}const seeded: B = new B().m(); \
             export function got(): number {{ return seeded.v; }}"
        ),
    );
}

#[test]
fn a_parent_typed_field_initializer_refuses_a_receiver_returning_method() {
    assert_refused_with_e0514(
        "parent field initializer",
        "class A { v: number = 0; self(): A { this.v = 5; return this; } } \
         class B extends A { m(): A { return super.self(); } } \
         class H { f: A = new B().m(); } \
         export function got(): number { return new H().f.v; }",
    );
}

#[test]
fn a_parent_typed_binding_refuses_a_receiver_returning_method() {
    assert_refused_with_e0514(
        "parent binding",
        &format!(
            "{PLAIN_CLASSES}export function got(): number {{ const b = new B(); \
             const a: A = b.m(); return a.v; }}"
        ),
    );
}

#[test]
fn a_parent_typed_argument_refuses_a_receiver_returning_method() {
    assert_refused_with_e0514(
        "parent argument",
        &format!(
            "{HEADER}export function got(): number {{ const b = new B(); return takeA(b.m()); }}"
        ),
    );
}

#[test]
fn a_parent_typed_array_element_refuses_a_receiver_returning_method() {
    assert_refused_with_e0514(
        "parent array element",
        &format!(
            "{PLAIN_CLASSES}export function got(): number {{ const b = new B(); \
             const xs: A[] = [b.m()]; return xs[0].v; }}"
        ),
    );
}

#[test]
fn a_three_level_receiver_return_in_a_parent_typed_slot_is_refused() {
    assert_refused_with_e0514(
        "three level",
        "class A { v: number = 0; self(): A { this.v = 5; return this; } } \
         class B extends A { m(): A { return super.self(); } } \
         class C extends B { n(): A { return super.m(); } } \
         export function got(): number { const c = new C(); const a: A = c.n(); return a.v; }",
    );
}

#[test]
fn a_conditional_receiver_return_in_a_parent_declared_method_is_refused() {
    assert_refused_with_e0514(
        "conditional return",
        "class A { v: number = 0; self(): A { this.v = 5; return this; } } \
         class B extends A { m(c: boolean): A { if (c) { return super.self(); } return new A(); } } \
         export function got(): number { const b = new B(); return b.m(true).v; }",
    );
}

#[test]
fn an_inferred_parent_typed_binding_refuses_a_receiver_returning_method() {
    assert_refused_with_e0514(
        "inferred binding",
        &format!(
            "{PLAIN_CLASSES}export function got(): number {{ const b = new B(); \
             let a = b.m(); return a.v; }}"
        ),
    );
}

#[test]
fn an_optional_parent_typed_slot_refuses_a_receiver_returning_method() {
    assert_refused_with_e0514(
        "optional parent slot",
        &format!(
            "{PLAIN_CLASSES}export function got(): number {{ const b = new B(); \
             const a: A | null = b.m(); return a === null ? 0 : a.v; }}"
        ),
    );
}

#[test]
fn an_inherited_receiver_return_in_a_parent_typed_slot_is_refused() {
    assert_refused_with_e0514(
        "inherited receiver",
        "class A { v: number = 0; self(): A { this.v = 5; return this; } } \
         class B extends A {} \
         export function got(): number { const b = new B(); const a: A = b.self(); return a.v; }",
    );
}

#[test]
fn the_other_parent_typed_value_positions_refuse_a_receiver_returning_method() {
    assert_refused_with_e0514(
        "parent assignment",
        &format!(
            "{PLAIN_CLASSES}export function got(): number {{ const b = new B(); \
             let z: A = new A(); z = b.m(); return z.v; }}"
        ),
    );
    assert_refused_with_e0514(
        "parent sequence tail",
        &format!(
            "{PLAIN_CLASSES}export function got(): number {{ const b = new B(); \
             const s: A = (1, b.m()); return s.v; }}"
        ),
    );
    assert_refused_with_e0514(
        "parent object literal field",
        &format!(
            "{PLAIN_CLASSES}export function got(): number {{ const b = new B(); \
             const o: {{ f: A }} = {{ f: b.m() }}; return 0; }}"
        ),
    );
    assert_refused_with_e0514(
        "parent compound assignment",
        &format!(
            "{PLAIN_CLASSES}export function got(): number {{ const b = new B(); \
             let z: A | null = null; z ??= b.m(); return z === null ? 0 : z.v; }}"
        ),
    );
    assert_refused_with_e0514(
        "parent module level initializer",
        &format!(
            "{PLAIN_CLASSES}const seeded: A = new B().m(); \
             export function got(): number {{ return seeded.v; }}"
        ),
    );
    assert_refused_with_e0514(
        "parent closure return",
        &format!(
            "{PLAIN_CLASSES}export function got(): number {{ const b = new B(); \
             const f = (): A => {{ return b.m(); }}; return f().v; }}"
        ),
    );
    assert_refused_with_e0514(
        "parent type assertion",
        &format!(
            "{PLAIN_CLASSES}export function got(): number {{ const b = new B(); \
             const a: A = b.m() as A; return a.v; }}"
        ),
    );
}

#[test]
fn a_subclass_typed_binding_still_returns_the_receiver_value() {
    let source = format!(
        "{PLAIN_CLASSES}export function got(): number {{ const b = new B(); \
         const a: B = b.m(); return a.v; }}"
    );
    assert_matches_node("subclass_binding", "fx_e514_subclass_binding", &source);
}

#[test]
fn untouched_receiver_methods_still_work() {
    let source = "class A { v: number = 0; self(): A { this.v = 5; return this; } } \
         class B extends A { make(): A { return new A(); } } \
         export function honest(): number { const b = new B(); const a: A = b.make(); return a.v; } \
         export function own(): number { const a: A = new A().self(); return a.v; }";
    let expected_honest = node_number("honest_method", source, "honest()");
    let expected_own = node_number("own_method", source, "own()");
    let out = compile(source);
    assert!(
        !out.has_errors(),
        "`untouched receiver methods` must be accepted; got {:?}",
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
         assert_eq!(fx_e514_untouched::honest(&ctx), {expected_honest:?}_f64, \"an honest \
         parent-returning method must be untouched\");\n    \
         assert_eq!(fx_e514_untouched::own(&ctx), {expected_own:?}_f64, \"the parent's own \
         receiver-returning method must be untouched\");\n    println!(\"ok\");\n}}\n"
    );
    let stdout = run_generated_crate("fx_e514_untouched", &rust, &main);
    assert!(stdout.contains("ok"), "got stdout:\n{stdout}");
}
