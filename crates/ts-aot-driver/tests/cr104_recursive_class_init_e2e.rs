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
        "ts_aot_cr104_field_init_{}_{}_{}",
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

fn forward_chain(prefix: &str, count: usize) -> String {
    let mut classes: Vec<String> = Vec::new();
    for index in 0..count - 1 {
        classes.push(format!(
            "class {prefix}{index} {{ x: number = (new {prefix}{next}()).x + 1; }}",
            next = index + 1
        ));
    }
    classes.push(format!(
        "class {prefix}{last} {{ x: number = 0; }}",
        last = count - 1
    ));
    classes.join(" ")
}

fn zero_array(count: usize) -> String {
    let mut text = String::from("[");
    for index in 0..count {
        if index > 0 {
            text.push_str(", ");
        }
        text.push('0');
    }
    text.push(']');
    text
}

const SELF_REFERENTIAL_INITIALIZER: &str = "class C { x: number = 1 ? 0 : new C().x; } \
     export function got(): number { const c = new C(); return c.x; }";

const MUTUAL_REFERENTIAL_INITIALIZER: &str = "class C { x: number = 1 ? 0 : new D().y; } \
     class D { y: number = 1 ? 0 : new C().x; } \
     export function got(): number { const c = new C(); return c.x; }";

const CYCLE_IN_AN_INDEX: &str = "let a: number[] = [0, 0, 0]; \
     class C { x: number = 1 ? 0 : new C().x; } \
     export function got(): number { a[new C().x] = 5; return a[0]; }";

#[test]
fn a_self_referential_field_initializer_compiles_and_matches_node() {
    assert_accepted_matches_node("cr104_recursive_self", SELF_REFERENTIAL_INITIALIZER, "0");
}

#[test]
fn a_mutually_recursive_field_initializer_compiles_and_matches_node() {
    assert_accepted_matches_node(
        "cr104_recursive_mutual",
        MUTUAL_REFERENTIAL_INITIALIZER,
        "0",
    );
}

#[test]
fn every_emit_stage_terminates_on_a_recursive_field_initializer() {
    for stage in [
        EmitStage::Hir,
        EmitStage::Mir,
        EmitStage::Rust,
        EmitStage::Crate,
    ] {
        for (label, source) in [
            ("self", SELF_REFERENTIAL_INITIALIZER),
            ("mutual", MUTUAL_REFERENTIAL_INITIALIZER),
        ] {
            let out = Driver::new().compile_source(
                "test.ts",
                source,
                &CompileOptions {
                    emit: stage,
                    module: true,
                },
            );
            let name = stage.as_str();
            assert!(
                !out.has_errors(),
                "cr104_recursive_{label}_{name}: `--emit {name}` must finish without errors; got \
                 {:?}",
                out.diagnostics
            );
        }
    }
}

#[test]
fn a_twenty_class_initializer_chain_still_compiles_and_matches_node() {
    let source = format!(
        "{}export function got(): number {{ return new C0().x; }}",
        forward_chain("C", 20)
    );
    assert_accepted_matches_node("cr104_recursive_chain20", &source, "19");
}

#[test]
fn a_seventeen_class_initializer_chain_is_accepted_in_an_index_position() {
    let source = format!(
        "{}let a: number[] = {}; \
         export function got(): number {{ a[new D0().x] = 5; return a[16] * 10 + a[0]; }}",
        forward_chain("D", 17),
        zero_array(17)
    );
    assert_accepted_matches_node("cr104_recursive_chain17", &source, "50");
}

#[test]
fn a_sixteen_class_initializer_chain_stays_accepted_in_an_index_position() {
    let source = format!(
        "{}let a: number[] = {}; \
         export function got(): number {{ a[new E0().x] = 5; return a[15] * 10 + a[0]; }}",
        forward_chain("E", 16),
        zero_array(16)
    );
    assert_accepted_matches_node("cr104_recursive_chain16", &source, "50");
}

#[test]
fn a_deep_query_does_not_poison_the_shallow_query_that_follows_it() {
    let source = format!(
        "{}class S {{ x: number = 0; }} \
         let a: number[] = {}; let c: number[] = {}; \
         export function got(): number {{ a[new D0().x] = 5; c[new S().x] = 7; \
         return a[16] * 10 + c[0] * 10 + a[0]; }}",
        forward_chain("D", 17),
        zero_array(17),
        zero_array(3)
    );
    assert_accepted_matches_node("cr104_recursive_deep_then_shallow", &source, "120");
}

#[test]
fn a_shallow_query_does_not_poison_the_deep_query_that_follows_it() {
    let source = format!(
        "{}class S {{ x: number = 0; }} \
         let a: number[] = {}; let c: number[] = {}; \
         export function got(): number {{ c[new S().x] = 7; a[new D0().x] = 5; \
         return a[16] * 10 + c[0] * 10 + a[0]; }}",
        forward_chain("D", 17),
        zero_array(17),
        zero_array(3)
    );
    assert_accepted_matches_node("cr104_recursive_shallow_then_deep", &source, "120");
}

#[test]
fn a_genuine_construction_cycle_inside_an_index_is_still_refused() {
    let label = "cr104_recursive_cycle_index";
    assert_eq!(
        node_value(label, CYCLE_IN_AN_INDEX),
        "5",
        "{label}: `node --experimental-strip-types` v26.13.1 prints 5, so the refusal must be \
         reported instead of an emitted value"
    );
    let out = compile(CYCLE_IN_AN_INDEX);
    let codes: Vec<&str> = out
        .diagnostics
        .errors()
        .map(|diagnostic| diagnostic.code.as_str())
        .collect();
    assert!(
        codes.contains(&"E0516"),
        "{label}: a construction cycle the analysis cannot bound must stay refused with E0516; got \
         {codes:?} with diagnostics {:?}",
        out.diagnostics
    );
    assert!(
        out.rust_source.is_none(),
        "{label}: a refused index update must not emit Rust; got:\n{:?}",
        out.rust_source
    );
}
