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

fn node_output(label: &str, source: &str) -> std::process::Output {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_cr104_closure_{}_{}_{}",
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
    output
}

fn node_value(label: &str, source: &str) -> String {
    let output = node_output(label, source);
    assert!(
        output.status.success(),
        "{label}: node --experimental-strip-types must run the fixture;\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn error_codes(out: &DriverOutput) -> Vec<&str> {
    out.diagnostics
        .errors()
        .map(|diagnostic| diagnostic.code.as_str())
        .collect()
}

fn assert_refused(label: &str, source: &str) -> DriverOutput {
    let out = compile(source);
    let codes = error_codes(&out);
    assert!(
        codes.contains(&"E0516"),
        "{label}: a call whose closure body reassigns the receiver must be refused with E0516; got \
         {codes:?} with diagnostics {:?}",
        out.diagnostics
    );
    assert!(
        out.rust_source.is_none(),
        "{label}: a refused index update must not emit Rust; got:\n{:?}",
        out.rust_source
    );
    out
}

fn assert_refused_after_node(label: &str, source: &str, node_expected: &str) {
    assert_eq!(
        node_value(label, source),
        node_expected,
        "{label}: `node --experimental-strip-types` v26.13.1 must print {node_expected}, so the \
         refusal must be reported instead of the wrong emitted value"
    );
    assert_refused(label, source);
}

fn main_that_prints(package: &str, rust: &str) -> String {
    let tla = if rust.contains("__ts_aot_dispatch_ts_aot_tla_main") {
        format!("{package}::__ts_aot_dispatch_ts_aot_tla_main(&ctx, &[]);")
    } else {
        String::new()
    };
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\n\
         struct NoHost;\n\
         impl Host for NoHost {{}}\n\n\
         fn main() {{\n    \
         let host = NoHost;\n    \
         let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    \
         {tla}\n    \
         println!(\"{{}}\", {package}::got(&ctx));\n}}\n"
    )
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
    let main = main_that_prints(label, &rust);
    let stdout = run_generated_crate(label, &rust, &main);
    let printed = stdout.lines().last().unwrap_or_default().trim().to_owned();
    assert_eq!(
        printed, expected,
        "{label}: the generated crate must print {expected}; got `{printed}` with stdout:\n{stdout}"
    );
}

const ARROW_IN_AN_INSTANCE_METHOD: &str = "let a: number[] = [0, 0, 0]; const b: number[] = [7, 7, 7]; \
     class K { m(): number { const inner = (): void => { a = b; }; inner(); return 0; } } \
     export function got(): number { a[new K().m()] = 5; return a[0] * 10 + b[0]; }";

const ARROW_IN_A_STATIC_METHOD: &str = "let a: number[] = [0, 0, 0]; const b: number[] = [7, 7, 7]; \
     class K { static m(): number { const inner = (): void => { a = b; }; inner(); return 0; } } \
     export function got(): number { a[K.m()] = 5; return a[0] * 10 + b[0]; }";

const ARROW_IN_A_SUPER_METHOD: &str = "let a: number[] = [0, 0, 0]; const b: number[] = [7, 7, 7]; \
     class B { m(): number { const inner = (): void => { a = b; }; inner(); return 0; } } \
     class K extends B { m(): number { return super.m(); } } \
     export function got(): number { a[new K().m()] = 5; return a[0] * 10 + b[0]; }";

const ARROW_DISPATCHED_THROUGH_A_FIELD: &str = "let a: number[] = [0, 0, 0]; const b: number[] = [7, 7, 7]; \
     class K { m(): number { const inner = (): void => { a = b; }; inner(); return 0; } } \
     class Holder { k: K = new K(); run(): number { a[this.k.m()] = 5; return a[0] * 10 + b[0]; } } \
     export function got(): number { return new Holder().run(); }";

const ARROW_IN_A_FREE_FUNCTION: &str = "let a: number[] = [0, 0, 0]; const b: number[] = [7, 7, 7]; \
     function f(): number { const inner = (): void => { a = b; }; inner(); return 0; } \
     export function got(): number { a[f()] = 5; return a[0] * 10 + b[0]; }";

const ARROW_DECLARED_AFTER_THE_CALL: &str = "let a: number[] = [0, 0, 0]; const b: number[] = [7, 7, 7]; \
     class K { m(): number { inner(); const inner = (): void => { a = b; }; return 0; } } \
     export function got(): number { a[new K().m()] = 5; return a[0] * 10 + b[0]; }";

const CLOSURE_DECLARED_AFTER_THE_CALLING_FUNCTION: &str = "let a: number[] = [0, 0, 0]; const b: number[] = [7, 7, 7]; \
     class K { m(): number { run(); return 0; } } \
     function run(): void { later(); } \
     const later = (): void => { const inner = (): void => { a = b; }; inner(); }; \
     export function got(): number { a[new K().m()] = 5; return a[0] * 10 + b[0]; }";

const ARROW_CALLING_A_REBINDING_HELPER: &str = "let a: number[] = [0, 0, 0]; const b: number[] = [7, 7, 7]; \
     function helper(): void { a = b; } \
     class K { m(): number { const inner = (): void => { helper(); }; inner(); return 0; } } \
     export function got(): number { a[new K().m()] = 5; return a[0] * 10 + b[0]; }";

const NESTED_ARROW_CHAIN: &str = "let a: number[] = [0, 0, 0]; const b: number[] = [7, 7, 7]; \
     class K { m(): number { const inner = (): void => { const deeper = (): void => { a = b; }; \
     deeper(); }; inner(); return 0; } } \
     export function got(): number { a[new K().m()] = 5; return a[0] * 10 + b[0]; }";

const ARROW_THAT_ONLY_READS: &str = "let a: number[] = [0, 0, 0]; \
     class K { m(): number { const peek = (): number => a[0]; peek(); return 0; } } \
     export function got(): number { a[new K().m()] = 5; return a[0] * 10 + a[1]; }";

const LOCAL_ARROW_THAT_ONLY_READS: &str = "class K { m(): number { const inner = (): number => 0; inner(); return 0; } } \
     export function got(): number { const a: number[] = [1, 2, 3]; a[new K().m()] = 5; return a[1] * 10 + a[0]; }";

#[test]
fn a_method_arrow_that_rebinds_the_receiver_is_refused() {
    assert_refused_after_node(
        "cr104_closure_instance_method",
        ARROW_IN_AN_INSTANCE_METHOD,
        "77",
    );
}

#[test]
fn a_static_method_arrow_that_rebinds_the_receiver_is_refused() {
    assert_refused_after_node(
        "cr104_closure_static_method",
        ARROW_IN_A_STATIC_METHOD,
        "77",
    );
}

#[test]
fn a_super_method_arrow_that_rebinds_the_receiver_is_refused() {
    assert_refused_after_node("cr104_closure_super_method", ARROW_IN_A_SUPER_METHOD, "77");
}

#[test]
fn a_field_dispatched_method_arrow_that_rebinds_the_receiver_is_refused() {
    assert_refused_after_node(
        "cr104_closure_field_dispatch",
        ARROW_DISPATCHED_THROUGH_A_FIELD,
        "77",
    );
}

#[test]
fn a_free_function_arrow_that_rebinds_the_receiver_is_refused() {
    assert_refused_after_node(
        "cr104_closure_free_function",
        ARROW_IN_A_FREE_FUNCTION,
        "77",
    );
}

#[test]
fn a_closure_declared_after_the_calling_function_is_refused() {
    assert_refused_after_node(
        "cr104_closure_declared_late",
        CLOSURE_DECLARED_AFTER_THE_CALLING_FUNCTION,
        "77",
    );
}

#[test]
fn a_rebinding_helper_called_from_an_arrow_is_refused() {
    assert_refused_after_node(
        "cr104_closure_helper",
        ARROW_CALLING_A_REBINDING_HELPER,
        "77",
    );
}

#[test]
fn a_nested_arrow_chain_that_rebinds_the_receiver_is_refused() {
    assert_refused_after_node("cr104_closure_nested", NESTED_ARROW_CHAIN, "77");
}

#[test]
fn an_arrow_declared_after_the_call_that_runs_it_is_refused() {
    let label = "cr104_closure_declared_after_call";
    let output = node_output(label, ARROW_DECLARED_AFTER_THE_CALL);
    assert!(
        !output.status.success(),
        "the node oracle for this fixture is a thrown `ReferenceError`: the arrow is declared \
         after the call that runs it, so node never reaches the write and there is no value to \
         match; got stdout:\n{}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert_refused(label, ARROW_DECLARED_AFTER_THE_CALL);
}

#[test]
fn a_global_arrow_that_only_reads_still_writes_the_receiver() {
    assert_accepted_matches_node("cr104_closure_read_only", ARROW_THAT_ONLY_READS, "50");
}

#[test]
fn a_local_arrow_that_only_reads_still_writes_the_receiver() {
    assert_accepted_matches_node(
        "cr104_closure_read_only_local",
        LOCAL_ARROW_THAT_ONLY_READS,
        "25",
    );
}
