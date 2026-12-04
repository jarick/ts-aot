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
        "ts_aot_cr104_faithful_{}_{}_{}",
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
    let output = node_stdout(label, source);
    assert!(
        output.status.success(),
        "{label}: node --experimental-strip-types must run the fixture;\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn compact(rust: &str) -> String {
    rust.chars().filter(|c| !c.is_whitespace()).collect()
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

const GUARDED_SELF: &str = "let depth = 0; \
     function bump(): boolean { depth = depth + 1; return depth > 3; } \
     class C { x: number = bump() ? 7 : new C().x; } \
     export function got(): number { const c = new C(); return c.x; }";

const DEAD_BRANCH: &str = "class C { x: number = 1 ? 0 : new C().x; } \
     export function got(): number { const c = new C(); return c.x; }";

const GUARDED_MUTUAL: &str = "let depth = 0; \
     function bump(): boolean { depth = depth + 1; return depth > 3; } \
     class C { x: number = bump() ? 7 : new D().y; } \
     class D { y: number = bump() ? 8 : new C().x; } \
     export function got(): number { const c = new C(); return c.x; }";

const FOR_COUNTER_GUARD: &str = "let depth = 0; \
     function bump(): boolean { let seen = 0; \
     for (let i = 0; i < 1; i = i + 1) { seen = seen + 1; } \
     depth = depth + seen; return depth > 3; } \
     class C { x: number = bump() ? 7 : new C().x; } \
     export function got(): number { const c = new C(); return c.x; }";

const PARAMETER_GUARD: &str = "let depth = 0; \
     function step(n: number): boolean { depth = depth + n; return depth > 3; } \
     class C { x: number = step(1) ? 7 : new C().x; } \
     export function got(): number { const c = new C(); return c.x; }";

const GETTER_GUARD: &str = "let depth = 0; \
     function bump(): boolean { depth = depth + 1; return depth > 3; } \
     class C { x: number = bump() ? 7 : new C().g; get g(): number { return this.x + 1; } } \
     export function got(): number { const c = new C(); return c.x; }";

const INNER_ALLOCATION_IN_A_FIELD: &str = "let depth = 0; \
     function bump(): boolean { depth = depth + 1; return depth > 3; } \
     class C { x: number = bump() ? 7 : new C().x; } \
     class Holder { c: C = new C(); y: number = 0; } \
     export function got(): number { const h = new Holder(); return h.c.x; }";

const GUARDED_SELF_WITH_CONSTRUCTOR: &str = "let depth = 0; \
     let ctor_calls = 0; \
     function bump(): boolean { depth = depth + 1; return depth > 3; } \
     class C { x: number = bump() ? 7 : new C().x; \
     constructor() { ctor_calls = ctor_calls + 1; } } \
     export function got(): number { const c = new C(); return c.x * 100 + ctor_calls; }";

const CYCLE_IN_AN_INDEX: &str = "let a: number[] = [0, 0, 0]; \
     class C { x: number = 1 ? 0 : new C().x; } \
     export function got(): number { a[new C().x] = 5; return a[0]; }";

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

#[test]
fn a_runtime_guarded_self_cycle_matches_node() {
    assert_accepted_matches_node("cr104_faithful_guarded_self", GUARDED_SELF, "7");
}

#[test]
fn a_statically_dead_branch_cycle_matches_node() {
    assert_accepted_matches_node("cr104_faithful_dead_branch", DEAD_BRANCH, "0");
}

#[test]
fn a_runtime_guarded_mutual_cycle_matches_node() {
    assert_accepted_matches_node("cr104_faithful_guarded_mutual", GUARDED_MUTUAL, "8");
}

#[test]
fn a_for_counter_guarded_cycle_matches_node() {
    assert_accepted_matches_node("cr104_faithful_for_guard", FOR_COUNTER_GUARD, "7");
}

#[test]
fn a_parameter_guarded_cycle_matches_node() {
    assert_accepted_matches_node("cr104_faithful_parameter_guard", PARAMETER_GUARD, "7");
}

#[test]
fn a_getter_guarded_cycle_matches_node() {
    assert_accepted_matches_node("cr104_faithful_getter_guard", GETTER_GUARD, "10");
}

#[test]
fn an_inner_allocation_stored_in_a_field_matches_node() {
    assert_accepted_matches_node(
        "cr104_faithful_field_store",
        INNER_ALLOCATION_IN_A_FIELD,
        "7",
    );
}

#[test]
fn a_guarded_cycle_with_a_constructor_still_runs_every_constructor_call() {
    assert_accepted_matches_node(
        "cr104_faithful_ctor_guard",
        GUARDED_SELF_WITH_CONSTRUCTOR,
        "704",
    );
}

#[test]
fn a_twenty_class_initializer_chain_matches_node() {
    let source = format!(
        "{}export function got(): number {{ return new C0().x; }}",
        forward_chain("C", 20)
    );
    assert_accepted_matches_node("cr104_faithful_chain20", &source, "19");
}

#[test]
fn a_genuine_construction_cycle_inside_an_index_is_still_refused() {
    let label = "cr104_faithful_cycle_index";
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
        "{label}: a construction cycle inside an index update must stay refused with E0516; got \
         {codes:?} with diagnostics {:?}",
        out.diagnostics
    );
    assert!(
        out.rust_source.is_none(),
        "{label}: a refused index update must not emit Rust; got:\n{:?}",
        out.rust_source
    );
}

#[test]
fn every_emit_stage_terminates_on_a_guarded_cycle() {
    for stage in [
        EmitStage::Hir,
        EmitStage::Mir,
        EmitStage::Rust,
        EmitStage::Crate,
    ] {
        for (label, source) in [
            ("guarded_self", GUARDED_SELF),
            ("guarded_mutual", GUARDED_MUTUAL),
            ("dead_branch", DEAD_BRANCH),
            ("for_guard", FOR_COUNTER_GUARD),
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
                "cr104_faithful_{label}_{name}: `--emit {name}` must finish without errors; got \
                 {:?}",
                out.diagnostics
            );
        }
    }
}

#[test]
fn the_generated_rust_recurses_through_a_per_class_field_initializer_helper() {
    let out = compile(GUARDED_SELF);
    assert!(
        !out.has_errors(),
        "the guarded cycle must be accepted; got {:?}",
        out.diagnostics
    );
    let rust = out.rust_source.expect("an accepted source must emit Rust");
    let norm = compact(&rust);
    let marker = "__ts_aot_class_field_init_";
    let start = norm.find(marker).unwrap_or_else(|| {
        panic!(
            "a re-entered class allocation must call a per-class field-init \
             helper instead of a default-initialized literal; got:\n{norm}"
        )
    });
    let digits: String = norm[start + marker.len()..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    assert!(
        !digits.is_empty(),
        "the field-init helper must carry a numeric identity; got:\n{norm}"
    );
    let ident = format!("{marker}{digits}");
    assert_eq!(
        norm.matches(&format!("fn{ident}")).count(),
        1,
        "exactly one helper declaration per cyclic class is required; got:\n{norm}"
    );
    let calls = norm.matches(&format!("{ident}(__ctx)")).count();
    assert!(
        calls >= 2,
        "the helper must be called from the enclosing function and again from its own recursive \
         re-entry, so the generated Rust recurses at runtime exactly as the source does; got \
         {calls} call(s) in:\n{norm}"
    );
}
