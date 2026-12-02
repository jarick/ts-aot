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

const RECEIVER_CLASSES: &str = "class A { v: number = 0; self(): A { this.v = 5; return this; } } \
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

fn receiver_message(name: &str) -> String {
    format!(
        "the method `{name}` returns its receiver, and the generated Rust gives it the subclass \
         type, but this position requires a different type; a subclass and its parent are distinct \
         structs in this AOT target, so the value cannot be used here; bind the result with the \
         subclass type or avoid the receiver-returning method in this position"
    )
}

fn node_number(label: &str, source: &str, expression: &str) -> f64 {
    let counter = NODE_FIXTURE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_cr_lower_classes_{}_{}_{}_{}",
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

fn refused_receiver_methods(source: &str) -> Vec<String> {
    let out = compile(source);
    let mut messages: Vec<String> = out
        .diagnostics
        .errors()
        .filter(|diagnostic| diagnostic.code.as_str() == "E0514")
        .map(|diagnostic| diagnostic.message.clone())
        .collect();
    assert_eq!(
        out.diagnostics.errors().count(),
        messages.len(),
        "only E0514 diagnostics are expected; got {:?}",
        out.diagnostics
    );
    assert!(
        out.rust_source.is_none(),
        "no Rust may be emitted when E0514 is reported; got:\n{:?}",
        out.rust_source
    );
    messages.sort();
    messages
}

#[test]
fn an_asserted_receiver_call_in_a_subclass_ternary_slot_is_accepted() {
    let source = format!(
        "{RECEIVER_CLASSES}export function got(): number {{ const c = true; const b = new B(); \
         const x: B = c ? (b.self() as B) : new B(); return x.v; }}"
    );
    assert_matches_node("ternary_assertion", "cr_lower_ternary_assertion", &source);
}

#[test]
fn a_nullable_receiver_method_argument_is_checked() {
    let source = format!(
        "class K {{ put(a: A): number {{ return a.v; }} }} {RECEIVER_CLASSES}\
         export function got(): number {{ const b = new B(); const k: K | null = new K(); \
         k?.put(b.m()); return 1; }}"
    );
    let mut expected = vec![receiver_message("m")];
    expected.sort();
    assert_eq!(
        refused_receiver_methods(&source),
        expected,
        "the argument of the optional-chained method call must be checked against the declared \
         parameter type of `K.put`"
    );
}

#[test]
fn an_assignment_result_in_a_parent_slot_is_checked() {
    let source = format!(
        "{RECEIVER_CLASSES}export function got(): number {{ const b = new B(); \
         let z: B = new B(); const a: A = (z = b.m() as B); return a.v; }}"
    );
    let mut expected = vec![receiver_message("m")];
    expected.sort();
    assert_eq!(
        refused_receiver_methods(&source),
        expected,
        "the assignment result flows into the `A` binding, so it must be checked against that slot"
    );
}

#[test]
fn standalone_and_subclass_typed_assignment_results_stay_valid() {
    let source = format!(
        "{RECEIVER_CLASSES}export function got(): number {{ const b = new B(); \
         let z: B = new B(); z = b.m() as B; const q: B = (z = b.m() as B); return q.v; }}"
    );
    assert_matches_node("assignment_result", "cr_lower_assignment_result", &source);
}

#[test]
fn both_assertion_constraints_are_checked_in_one_walk() {
    let source = "class A { v: number = 0; self(): A { this.v = 5; return this; } } \
         class B extends A { m(): A { return super.self(); } } \
         class C extends A { n(): A { return super.self(); } } \
         export function got(): number { const b = new B(); const c = new C(); \
         const xs: C[] = [c.n(), b.m()] as B[]; return xs.length; }";
    let mut expected = vec![receiver_message("m"), receiver_message("n")];
    expected.sort();
    assert_eq!(
        refused_receiver_methods(source),
        expected,
        "the assertion target and the enclosing array slot are two constraints on the same value; \
         both must be checked"
    );
}
