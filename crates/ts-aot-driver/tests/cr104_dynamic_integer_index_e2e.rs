use std::fmt::Write as _;

use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};
use ts_aot_test_support::{run_generated_crate, run_generated_crate_output};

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

const DYNAMIC_INTEGER_INDEX_READS: &str = "const g: number[] = [1, 2, 3]; \
     export function negative(): number { const k = 0 - 1; return g[k]; } \
     export function coalesced(): number { const k = 0 - 1; return g[k] ?? -1; } \
     export function inRange(): number { const k = 1; return g[k]; } \
     export function fromAParameter(k: number): number { return g[k]; }";

#[test]
fn a_negative_dynamic_integer_index_is_refused_at_runtime() {
    let source = "const g: number[] = [1, 2, 3]; \
         export function got(): number { const k = 0 - 1; return g[k]; }";
    let rust = rust_of(source);
    let main = main_that_prints("cr104_negative_integer_index", &rust, &["got"]);
    let output = run_generated_crate_output("cr104_negative_integer_index", &rust, &main);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success(),
        "a negative dynamic integer index must be refused at runtime instead of wrapping into a \
         huge `usize`; stderr:\n{stderr}"
    );
    assert!(
        stderr.contains("is not a valid array index"),
        "the refusal must be the documented array-index diagnostic; stderr:\n{stderr}"
    );
}

#[test]
fn an_in_range_dynamic_integer_index_still_reads_the_element() {
    run_sequence(
        "cr104_integer_index_ok",
        DYNAMIC_INTEGER_INDEX_READS,
        &["inRange"],
        &["2"],
    );
}

#[test]
fn a_negative_dynamic_integer_index_in_a_coalesce_reads_absent() {
    run_sequence(
        "cr104_integer_index_coalesce",
        DYNAMIC_INTEGER_INDEX_READS,
        &["coalesced"],
        &["-1"],
    );
}

#[test]
fn a_dynamic_integer_index_is_canonicalised_at_the_index_use_site() {
    let rust = rust_of(DYNAMIC_INTEGER_INDEX_READS);
    let compact: String = rust.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        compact.contains("__ts_aot_array_index((k)asf64)"),
        "a dynamic integer index must go through the canonical array-index helper; got:\n{compact}"
    );
    assert!(
        compact.contains("__ts_aot_array_index_or_absent((k)asf64)"),
        "a dynamic integer index that flows into `??` must go through the canonical-or-absent \
         helper; got:\n{compact}"
    );
}
