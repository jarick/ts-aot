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

const OPTIONAL_ARRAY_INDEX_READS: &str = "const g: number[] = [1, 2, 3]; \
     function take(a: number[] | undefined, k: number): number | undefined { return a[k]; } \
     export function present(): number { return take(g, 1) ?? -1; } \
     export function absent(): number { return take(g, 9) ?? -1; }";

#[test]
fn an_optional_array_parameter_read_uses_the_element_type() {
    run_sequence(
        "cr104_optional_array_index",
        OPTIONAL_ARRAY_INDEX_READS,
        &["present", "absent"],
        &["2", "-1"],
    );
}

#[test]
fn an_optional_array_parameter_read_does_not_pass_the_read_type_as_the_element_type() {
    let rust = rust_of(OPTIONAL_ARRAY_INDEX_READS);
    let compact: String = rust.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        !compact.contains("__ts_aot_array_get_or_default::<Option<f64>>(&a"),
        "the optional array must be unwrapped before the read, not passed as `&Option<Vec<_>>` \
         to a helper that wants a slice; got:\n{compact}"
    );
    assert!(
        compact.contains("__ts_aot_array_get::<f64>(__ts_array"),
        "the read must use the array's element type; got:\n{compact}"
    );
}

#[test]
fn reading_an_index_of_an_undefined_array_throws_like_node() {
    let source = "const g: number[] = [1, 2, 3]; \
         function take(a: number[] | undefined, k: number): number | undefined { return a[k]; } \
         export function got(): number { return take(undefined, 1) ?? -1; }";
    let rust = rust_of(source);
    let main = main_that_prints("cr104_undefined_array_index", &rust, &["got"]);
    let output = run_generated_crate_output("cr104_undefined_array_index", &rust, &main);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success(),
        "`node --experimental-strip-types` v26.13.1 throws a TypeError for an index read of \
         `undefined`, so the generated crate must abort; stderr:\n{stderr}"
    );
    assert!(
        stderr.contains("cannot read an index of an undefined value"),
        "the abort must name the undefined receiver; stderr:\n{stderr}"
    );
}
