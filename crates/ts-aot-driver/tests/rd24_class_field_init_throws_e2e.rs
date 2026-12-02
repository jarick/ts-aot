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
        "ts_aot_rd24_throws_{}_{}_{}",
        std::process::id(),
        label,
        counter
    ));
    std::fs::create_dir_all(&dir).expect("create the node fixture directory");
    let file = dir.join("fixture.ts");
    std::fs::write(&file, format!("{source}\nconsole.log(String(mid()));\n"))
        .expect("write the node fixture");
    let output = std::process::Command::new("node")
        .arg("--experimental-strip-types")
        .arg(&file)
        .output()
        .expect("run node --experimental-strip-types");
    let _ = std::fs::remove_dir_all(&dir);
    output
}

fn node_value(label: &str, source: &str) -> String {
    let output = node_stdout(label, source);
    assert!(
        output.status.success(),
        "{label}: node --experimental-strip-types must run the fixture;\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn main_that_reports_result(package: &str) -> String {
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\n\
         struct NoHost;\n\
         impl Host for NoHost {{}}\n\n\
         fn main() {{\n    \
         let host = NoHost;\n    \
         let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    \
         let printed = match {package}::mid(&ctx) {{\n        \
         Ok(value) => format!(\"ok:{{value}}\"),\n        \
         Err(error) => format!(\"err:{{error}}\"),\n    \
         }};\n    \
         println!(\"{{printed}}\");\n}}\n"
    )
}

fn printed_value(package: &str, rust: &str, label: &str) -> String {
    let main = main_that_reports_result(package);
    let stdout = run_generated_crate(label, rust, &main);
    stdout.lines().last().unwrap_or_default().trim().to_owned()
}

fn assert_accepted_matches_node(label: &str, source: &str, expected: &str) {
    assert_eq!(
        node_value(label, source),
        expected,
        "{label}: `node --experimental-strip-types` v26.13.1 must print {expected}, so an accepted \
         source must print {expected}"
    );
    let out = compile(source);
    assert!(
        !out.has_errors(),
        "{label}: the AOT compiler must keep accepting this source; got {:?}",
        out.diagnostics
    );
    let rust = out.rust_source.expect("an accepted source must emit Rust");
    assert_eq!(
        printed_value(label, &rust, label),
        format!("ok:{expected}"),
        "{label}: the generated crate must reach the value node reaches"
    );
}

const REPRO: &str = "let depth = 0; \
     function boom(): number { if (depth > 0) { throw 1; } return 2; } \
     class C { x: number = boom() + (1 ? 0 : new C().x); } \
     export function mid(): number { if (depth > 0) { throw 1; } return new C().x; }";

const LIVE_BRANCH: &str = "let depth = 0; \
     function tick(): number { depth = depth + 1; return depth; } \
     function boom(): number { if (depth > 10) { throw 1; } return 2; } \
     class C { x: number = tick() + (depth < 3 ? new C().x : boom()); } \
     export function mid(): number { if (depth > 10) { throw 1; } return new C().x; }";

const THROWING_METHOD: &str = "let depth = 0; \
     class D { m(): number { if (depth > 0) { throw 1; } return 3; } } \
     class C { x: number = new D().m() + (1 ? 0 : new C().x); } \
     export function mid(): number { if (depth > 0) { throw 1; } return new C().x; }";

const DIRECT_THROW: &str = "let midGuard = 0; \
     function boom(): number { throw 1; } \
     class C { x: number = boom(); } \
     export function mid(): number { if (midGuard > 0) { throw 1; } return new C().x; }";

const NON_CYCLIC: &str = "let depth = 0; \
     function boom(): number { if (depth > 0) { throw 1; } return 5; } \
     class C { x: number = boom(); } \
     export function mid(): number { if (depth > 0) { throw 1; } return new C().x; }";

const NON_PROPAGATING_CALLER: &str = "let depth = 0; \
     function boom(): number { if (depth > 0) { throw 1; } return 2; } \
     class C { x: number = boom() + (1 ? 0 : new C().x); } \
     export function plain(): number { return new C().x; }";

const NON_THROWING_CYCLE: &str = "class C { x: number = 1 ? 0 : new C().x; } \
     export function mid(): number { return new C().x; }";

#[test]
fn the_repro_propagates_the_initializer_throw_and_matches_node() {
    assert_accepted_matches_node("rd24_throws_repro", REPRO, "2");
}

#[test]
fn a_cyclic_initializer_whose_throwing_branch_is_live_matches_node() {
    assert_accepted_matches_node("rd24_throws_live", LIVE_BRANCH, "8");
}

#[test]
fn an_initializer_that_calls_a_throwing_method_matches_node() {
    assert_accepted_matches_node("rd24_throws_method", THROWING_METHOD, "3");
}

#[test]
fn a_non_cyclic_class_with_a_throwing_initializer_still_matches_node() {
    assert_accepted_matches_node("rd24_throws_non_cyclic", NON_CYCLIC, "5");
}

#[test]
fn an_initializer_that_throws_unconditionally_reaches_the_error_path() {
    let label = "rd24_throws_direct";
    let node = node_stdout(label, DIRECT_THROW);
    assert!(
        !node.status.success(),
        "{label}: the node fixture must throw while constructing the class"
    );
    assert!(
        String::from_utf8_lossy(&node.stderr).contains('1'),
        "{label}: node must report the thrown value; stderr:\n{}",
        String::from_utf8_lossy(&node.stderr)
    );
    let out = compile(DIRECT_THROW);
    assert!(
        !out.has_errors(),
        "{label}: the field initializer throw must be propagated, not refused; got {:?}",
        out.diagnostics
    );
    let rust = out.rust_source.expect("an accepted source must emit Rust");
    assert_eq!(
        printed_value(label, &rust, label),
        "err:1",
        "{label}: the generated crate must fail through its own error path"
    );
}

#[test]
fn a_non_propagating_caller_is_refused_while_naming_the_class_field_initializer() {
    let label = "rd24_throws_non_propagating";
    let out = compile(NON_PROPAGATING_CALLER);
    let errors: Vec<&str> = out
        .diagnostics
        .errors()
        .map(|diagnostic| diagnostic.message.as_str())
        .collect();
    assert_eq!(
        errors.len(),
        1,
        "{label}: exactly one diagnostic must describe the unsupported site; got {errors:?}"
    );
    assert!(
        errors[0].contains("field initializer of `C`"),
        "{label}: the diagnostic must name the class field initializer; got {:?}",
        errors[0]
    );
    assert!(
        !errors[0].contains("the call to `boom`"),
        "{label}: the diagnostic must not blame the function the initializer calls; got {:?}",
        errors[0]
    );
    assert!(
        out.rust_source.is_none(),
        "{label}: a refused source must not emit Rust"
    );
}

#[test]
fn a_cyclic_class_whose_initializer_cannot_throw_keeps_a_plain_helper() {
    let out = compile(NON_THROWING_CYCLE);
    assert!(
        !out.has_errors(),
        "a non-throwing cyclic initializer must stay accepted; got {:?}",
        out.diagnostics
    );
    let rust = out.rust_source.expect("an accepted source must emit Rust");
    let norm: String = rust.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        norm.contains("__ts_aot_class_field_init_"),
        "the re-entered allocation must still go through a per-class helper; got:\n{norm}"
    );
    assert!(
        !norm.contains("Result<C,"),
        "a helper whose initializers cannot throw must keep returning the class directly; got:\n{norm}"
    );
}
