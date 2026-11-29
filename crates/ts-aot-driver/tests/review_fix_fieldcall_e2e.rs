use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};
use ts_aot_test_support::{check_generated_crate, run_generated_crate};

fn compile_module(source: &str) -> DriverOutput {
    Driver::new().compile_source(
        "test.ts",
        source,
        &CompileOptions {
            emit: EmitStage::Rust,
            module: true,
        },
    )
}

fn rust_of(source: &str) -> String {
    let out = compile_module(source);
    assert!(
        !out.has_errors(),
        "must compile through the full pipeline; got {:?}",
        out.diagnostics
    );
    out.rust_source
        .expect("emit-rust must populate rust_source")
}

fn main_that_asserts(package: &str, expected: &str) -> String {
    format!(
        r#"
use ts_aot_runtime::{{Bump, Ctx, Host}};

struct NoHost;
impl Host for NoHost {{}}

fn main() {{
    let host = NoHost;
    let bump = Bump::new();
    let ctx = Ctx {{ arena: &bump, host: &host }};
    assert_eq!({package}::got(&ctx), {expected});
    println!("ok");
}}
"#
    )
}

fn runs_to(package: &str, source: &str, expected: &str) {
    let rust = rust_of(source);
    check_generated_crate(package, &rust);
    let stdout = run_generated_crate(package, &rust, &main_that_asserts(package, expected));
    assert!(stdout.contains("ok"), "got stdout:\n{stdout}");
}

#[test]
fn a_call_of_a_locally_bound_object_literal_closure_field_returns_the_node_value() {
    const SOURCE: &str = "export function got(): number { \
         const o = { f: (): number => 7 }; return o.f(); }";
    runs_to("fieldcall_local_object_literal_closure", SOURCE, "7.0");
}
