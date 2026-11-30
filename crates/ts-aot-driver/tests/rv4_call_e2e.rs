use std::sync::atomic::{AtomicU64, Ordering};

use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};
use ts_aot_test_support::{check_generated_crate, run_generated_crate};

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

fn rust_of(label: &str, source: &str) -> String {
    let out = compile(source);
    assert!(
        !out.has_errors(),
        "{label}: must compile through the full pipeline; got {:?}",
        out.diagnostics
    );
    out.rust_source
        .expect("emit-rust must populate rust_source")
}

fn node_got(label: &str, source: &str) -> String {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_rv4_call_{}_{}_{}",
        std::process::id(),
        label,
        counter
    ));
    std::fs::create_dir_all(&dir).expect("create the node fixture directory");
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
        "{label}: node --experimental-strip-types must run the fixture;\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn run_main(label: &str, rust: &str, main: &str) -> String {
    check_generated_crate(label, rust);
    run_generated_crate(label, rust, main)
}

#[test]
fn an_optional_callee_reads_a_pure_argument_before_a_later_side_effecting_argument() {
    const LABEL: &str = "rv4_optional_callee_order";
    const SOURCE: &str = "let a = 1; \
         function bump(): number { a = 2; return 0 } \
         export function call(f: ((x: number, y: number) => number) | null): number { \
             const r: number | null = f(a, bump()); \
             return r ?? -1; \
         } \
         export function got(): number { \
             const g = (x: number, y: number): number => x * 10 + y; \
             return call(g); \
         }";
    const MAIN: &str = r#"
use ts_aot_runtime::{Bump, Ctx, Host};

struct NoHost;
impl Host for NoHost {}

fn main() {
    let host = NoHost;
    let bump = Bump::new();
    let ctx = Ctx { arena: &bump, host: &host };
    assert_eq!(rv4_optional_callee_order::got(&ctx), 10.0);
    println!("ok");
}
"#;
    assert_eq!(
        node_got(LABEL, SOURCE),
        "10",
        "{LABEL}: node must read `a` as 1 before `bump()` mutates it"
    );
    let rust = rust_of(LABEL, SOURCE);
    let stdout = run_main(LABEL, &rust, MAIN);
    assert!(stdout.contains("ok"), "{LABEL}: got stdout:\n{stdout}");
}

#[test]
fn an_optional_callee_reads_a_pure_argument_before_a_later_conditional_argument() {
    const LABEL: &str = "rv4_conditional_argument_order";
    const SOURCE: &str = "let a = 1; \
         let cond = true; \
         function bump(): number { a = 2; return 0 } \
         export function call(f: ((x: number, y: number) => number) | null): number { \
             const r: number | null = f(a, cond ? bump() : 0); \
             return r ?? -1; \
         } \
         export function got(): number { \
             const g = (x: number, y: number): number => x * 10 + y; \
             return call(g); \
         }";
    const MAIN: &str = r#"
use ts_aot_runtime::{Bump, Ctx, Host};

struct NoHost;
impl Host for NoHost {}

fn main() {
    let host = NoHost;
    let bump = Bump::new();
    let ctx = Ctx { arena: &bump, host: &host };
    assert_eq!(rv4_conditional_argument_order::got(&ctx), 10.0);
    println!("ok");
}
"#;
    assert_eq!(
        node_got(LABEL, SOURCE),
        "10",
        "{LABEL}: node must evaluate the earlier `a` read before the later conditional argument"
    );
    let rust = rust_of(LABEL, SOURCE);
    let stdout = run_main(LABEL, &rust, MAIN);
    assert!(stdout.contains("ok"), "{LABEL}: got stdout:\n{stdout}");
}

#[test]
fn an_optional_callee_still_evaluates_a_conditional_argument_before_a_later_pure_argument() {
    const LABEL: &str = "rv4_conditional_first_argument";
    const SOURCE: &str = "let a = 1; \
         let cond = true; \
         function bump(): number { a = 2; return 0 } \
         export function call(f: ((x: number, y: number) => number) | null): number { \
             const r: number | null = f(cond ? bump() : 0, a); \
             return r ?? -1; \
         } \
         export function got(): number { \
             const g = (x: number, y: number): number => x * 10 + y; \
             return call(g); \
         }";
    const MAIN: &str = r#"
use ts_aot_runtime::{Bump, Ctx, Host};

struct NoHost;
impl Host for NoHost {}

fn main() {
    let host = NoHost;
    let bump = Bump::new();
    let ctx = Ctx { arena: &bump, host: &host };
    assert_eq!(rv4_conditional_first_argument::got(&ctx), 2.0);
    println!("ok");
}
"#;
    assert_eq!(
        node_got(LABEL, SOURCE),
        "2",
        "{LABEL}: node must let the earlier conditional argument mutate `a` before it is read"
    );
    let rust = rust_of(LABEL, SOURCE);
    let stdout = run_main(LABEL, &rust, MAIN);
    assert!(stdout.contains("ok"), "{LABEL}: got stdout:\n{stdout}");
}

#[test]
fn a_field_write_inside_a_loop_enclosing_the_call_is_prior_evidence() {
    const LABEL: &str = "rv4_loop_field_write";
    const SOURCE: &str = "class B { \
             f: () => number; \
             g(): number { \
                 let i = 0; \
                 while (i < 2) { \
                     if (i > 0) { return this.f(); } \
                     this.f = (): number => 9; \
                     i = i + 1; \
                 } \
                 return 0; \
             } \
         } \
         export function got(): number { return new B().g(); }";
    const MAIN: &str = r#"
use ts_aot_runtime::{Bump, Ctx, Host};

struct NoHost;
impl Host for NoHost {}

fn main() {
    let host = NoHost;
    let bump = Bump::new();
    let ctx = Ctx { arena: &bump, host: &host };
    assert_eq!(rv4_loop_field_write::got(&ctx), 9.0);
    println!("ok");
}
"#;
    assert_eq!(
        node_got(LABEL, SOURCE),
        "9",
        "{LABEL}: node must see the closure written on the first iteration"
    );
    let rust = rust_of(LABEL, SOURCE);
    let stdout = run_main(LABEL, &rust, MAIN);
    assert!(stdout.contains("ok"), "{LABEL}: got stdout:\n{stdout}");
}
