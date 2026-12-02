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

fn main_that_prints(package: &str) -> String {
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\n\
         struct NoHost;\n\
         impl Host for NoHost {{}}\n\n\
         fn main() {{\n    \
         let host = NoHost;\n    \
         let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    \
         println!(\"{{}}\", {package}::got(&ctx));\n}}\n"
    )
}

fn node_prints_fn(label: &str, source: &str, function: &str) -> String {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_rd24_base_init_{}_{}_{}",
        std::process::id(),
        label,
        counter
    ));
    std::fs::create_dir_all(&dir).expect("create the node fixture directory");
    let file = dir.join("fixture.ts");
    std::fs::write(
        &file,
        format!("{source}\nconsole.log(String({function}()));\n"),
    )
    .expect("write the node fixture");
    let output = std::process::Command::new("node")
        .arg("--experimental-strip-types")
        .arg(&file)
        .output()
        .expect("run node --experimental-strip-types");
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        output.status.success(),
        "{label}: node --experimental-strip-types must run the fixture;\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn node_prints(label: &str, source: &str) -> String {
    node_prints_fn(label, source, "got")
}

fn assert_matches_node(label: &str, source: &str, expected: &str) {
    assert_eq!(
        node_prints(label, source),
        expected,
        "{label}: `node --experimental-strip-types` v26.13.1 prints {expected} for this source"
    );
    let out = compile(source);
    assert!(
        !out.has_errors(),
        "{label}: the subclass construction must be accepted; got {:?}",
        out.diagnostics
    );
    let rust = out.rust_source.expect("an accepted source must emit Rust");
    let main = main_that_prints(label);
    let stdout = run_generated_crate(label, &rust, &main);
    let printed = stdout.lines().last().unwrap_or_default().trim().to_owned();
    assert_eq!(
        printed, expected,
        "{label}: the generated crate must print {expected}; got `{printed}` with stdout:\n{stdout}"
    );
}

const REPRO: &str = "class Base { b: number = 1; } \
     class Derived extends Base { d: number = 7; } \
     export function got(): number { const x = new Derived(); return x.d * 10 + x.b; }";

const MULTI_LEVEL: &str = "class A { a: number = 1; } \
     class B extends A { b: number = 2; } \
     class C extends B { c: number = 3; } \
     export function got(): number { const x = new C(); return x.a * 100 + x.b * 10 + x.c; }";

const ORDER: &str = "let log = 0; \
     function mark(n: number): number { log = log * 10 + n; return n; } \
     class Base { b: number = mark(1); } \
     class Derived extends Base { d: number = mark(2); } \
     export function got(): number { const x = new Derived(); return log * 100 + x.b * 10 + x.d; }";

const INHERITED_METHOD: &str = "class Base { b: number = 4; } \
     class Derived extends Base { d: number = 7; plus(): number { return this.b + this.d; } } \
     export function got(): number { return new Derived().plus(); }";

const THROWING_BASE_INITIALIZER: &str = "let depth = 0; \
     function boom(): number { if (depth > 0) { throw 1; } return 6; } \
     class Base { b: number = boom(); } \
     class Derived extends Base { d: number = 7; } \
     export function mid(): number { if (depth > 0) { throw 1; } return new Derived().d * 10 + new Derived().b; }";

const BASE_INITIALIZER_FIELD_RECEIVER: &str = "class Base { a: number[] = [1, 2, 3]; } \
     class Derived extends Base { pure(): number { return 1; } \
     run(): number { this.a[this.pure()] = 5; return this.a[1] * 10; } } \
     export function got(): number { return new Derived().run(); }";

#[test]
fn a_subclass_runs_the_base_field_initializer() {
    assert_matches_node("rd24_base_repro", REPRO, "71");
}

#[test]
fn a_three_level_chain_runs_every_base_initializer() {
    assert_matches_node("rd24_base_multi", MULTI_LEVEL, "123");
}

#[test]
fn base_initializers_run_before_derived_initializers() {
    assert_matches_node("rd24_base_order", ORDER, "1212");
}

#[test]
fn an_inherited_method_sees_the_base_initializer_value() {
    assert_matches_node("rd24_base_method", INHERITED_METHOD, "11");
}

#[test]
fn a_throwing_base_initializer_propagates_through_the_subclass() {
    let label = "rd24_base_throw";
    assert_eq!(
        node_prints_fn(label, THROWING_BASE_INITIALIZER, "mid"),
        "76",
        "{label}: the subclass construction must reach both initialized fields"
    );
    let out = compile(THROWING_BASE_INITIALIZER);
    assert!(
        !out.has_errors(),
        "{label}: the inherited throwing initializer must propagate; got {:?}",
        out.diagnostics
    );
    let rust = out.rust_source.expect("an accepted source must emit Rust");
    let main = format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\n\
         struct NoHost;\n\
         impl Host for NoHost {{}}\n\n\
         fn main() {{\n    \
         let host = NoHost;\n    \
         let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    \
         let printed = match {label}::mid(&ctx) {{\n        \
         Ok(value) => format!(\"{{value}}\"),\n        \
         Err(error) => format!(\"err:{{error}}\"),\n    \
         }};\n    \
         println!(\"{{printed}}\");\n}}\n"
    );
    let stdout = run_generated_crate(label, &rust, &main);
    let printed = stdout.lines().last().unwrap_or_default().trim().to_owned();
    assert_eq!(
        printed, "76",
        "{label}: the crate must print 76; got:\n{stdout}"
    );
}

#[test]
fn a_base_array_field_initializer_is_a_field_receiver_the_subclass_uses() {
    assert_matches_node("rd24_base_array", BASE_INITIALIZER_FIELD_RECEIVER, "50");
}

const OVERRIDDEN_FIELD: &str = "class Base { x: number = 2; } \
     class Derived extends Base { x: number = 9; } \
     export function got(): number { const d = new Derived(); return d.x; }";

const OVERRIDDEN_FIELD_SIDE_EFFECT: &str = "let log = 0; \
     function mark(n: number): number { log = log * 10 + n; return n; } \
     class Base { x: number = mark(1); } \
     class Derived extends Base { x: number = mark(2); } \
     export function got(): number { const d = new Derived(); return log * 100 + d.x; }";

#[test]
fn an_overridden_field_is_declared_once_and_keeps_the_derived_value() {
    assert_matches_node("rd24_base_override", OVERRIDDEN_FIELD, "9");
}

#[test]
fn an_overridden_base_initializer_still_runs_its_side_effect() {
    assert_matches_node(
        "rd24_base_override_effect",
        OVERRIDDEN_FIELD_SIDE_EFFECT,
        "1202",
    );
}
