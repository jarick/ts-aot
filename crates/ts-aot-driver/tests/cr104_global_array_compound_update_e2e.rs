use std::fmt::Write as _;

use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};
use ts_aot_test_support::run_generated_crate;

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

fn rust_of(source: &str) -> String {
    let out = compile(source);
    assert!(
        !out.has_errors(),
        "must compile through the full pipeline; got {:?}",
        out.diagnostics
    );
    out.rust_source
        .expect("emit-rust must populate rust_source")
}

fn main_that_prints(package: &str, rust: &str, entries: &[&str]) -> String {
    let tla = if rust.contains("__ts_aot_dispatch_ts_aot_tla_main") {
        format!("{package}::__ts_aot_dispatch_ts_aot_tla_main(&ctx, &[]);")
    } else {
        String::new()
    };
    let mut prints = String::new();
    for entry in entries {
        let _ = writeln!(prints, "    println!(\"{{}}\", {package}::{entry}(&ctx));");
    }
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\n\
         struct NoHost;\n\
         impl Host for NoHost {{}}\n\n\
         fn main() {{\n    \
         let host = NoHost;\n    \
         let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    \
         {tla}\n{prints}}}\n"
    )
}

fn run_sequence(package: &str, source: &str, entries: &[&str], expected: &[&str]) {
    let rust = rust_of(source);
    let main = main_that_prints(package, &rust, entries);
    let stdout = run_generated_crate(package, &rust, &main);
    let printed: Vec<String> = stdout
        .lines()
        .map(|line| line.trim().to_owned())
        .filter(|line| !line.is_empty())
        .collect();
    let expected: Vec<String> = expected.iter().map(|value| (*value).to_owned()).collect();
    assert_eq!(
        printed, expected,
        "`node --experimental-strip-types` v26.13.1 prints {expected:?} for this source, so the \
         generated crate must print the same; got {printed:?} with stdout:\n{stdout}"
    );
}

const GLOBAL_COMPOUND_UPDATES: &str = "const g: number[] = [1, 2, 3]; \
     export function byLiteral(): number { g[0] += 1; return g[0]; } \
     export function byConst(): number { const k = 1; g[k] += 10; return g[k]; } \
     export function byLet(): number { let i = 2; g[i] += 100; return g[i]; } \
     export function byIncrement(): number { g[0]++; return g[0]; }";

#[test]
fn a_global_array_compound_update_reads_and_writes_the_global() {
    run_sequence(
        "cr104_global_compound",
        GLOBAL_COMPOUND_UPDATES,
        &["byLiteral", "byConst", "byLet", "byIncrement"],
        &["2", "12", "103", "3"],
    );
}

#[test]
fn a_global_array_compound_update_does_not_materialise_the_global_as_an_element() {
    let rust = rust_of(GLOBAL_COMPOUND_UPDATES);
    let compact: String = rust.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        !compact.contains("letmut__tmp0:f64="),
        "the compound update must not bind the whole global array into an `f64` temporary; got:\n{compact}"
    );
    assert!(
        compact.contains("__ts_aot_array_set(&mut(&mut*"),
        "the compound update must write through the global's own place; got:\n{compact}"
    );
}
