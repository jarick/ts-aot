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

fn compact(rust: &str) -> String {
    rust.chars().filter(|c| !c.is_whitespace()).collect()
}

fn main_that_prints(package: &str, tla: bool) -> String {
    let tla_call = if tla {
        format!("{package}::__ts_aot_dispatch_ts_aot_tla_main(&ctx, &[]);\n    ")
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
         {tla_call}println!(\"{{}}\", {package}::got(&ctx));\n}}\n"
    )
}

fn run_ok(package: &str, source: &str, expected: &str, tla: bool) -> String {
    let rust = rust_of(source);
    let stdout = run_generated_crate(package, &rust, &main_that_prints(package, tla));
    let printed = stdout.lines().last().unwrap_or_default().trim().to_owned();
    assert_eq!(
        printed, expected,
        "`node --experimental-strip-types` prints {expected} for this source, so the generated \
         crate must print {expected}; got `{printed}` with stdout:\n{stdout}"
    );
    compact(&rust)
}

fn run_throws(package: &str, source: &str, needle: &str, tla: bool) {
    let rust = rust_of(source);
    let output = run_generated_crate_output(package, &rust, &main_that_prints(package, tla));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success(),
        "the generated crate must abort instead of panicking silently or writing the wrong slot; \
         stderr:\n{stderr}"
    );
    assert!(
        stderr.contains(needle),
        "the generated crate must report {needle:?}; stderr:\n{stderr}"
    );
}

const APPEND_GLOBAL: &str = "const g: number[] = [1, 2]; \
     export function got(): number { g[g.length] = 9; return g.length * 10 + g[2]; }";

const APPEND_LOCAL: &str = "export function got(): number { \
     const a: number[] = [1, 2]; a[a.length] = 9; return a.length * 10 + a[2]; }";

const APPEND_PARAMETER: &str = "export function got(): number { \
     const a: number[] = [1, 2]; return f(a); } \
     function f(a: number[]): number { a[a.length] = 9; return a.length * 10 + a[2]; }";

const APPEND_CAPTURED: &str = "export function got(): number { \
     const a: number[] = [1, 2]; const f = (): number => { a[a.length] = 9; \
     return a.length * 10 + a[2]; }; return f(); }";

const APPEND_CLASS_FIELD: &str = "export class C { a: number[] = [1, 2]; \
     m(): number { this.a[this.a.length] = 9; return this.a.length * 10 + this.a[2]; } } \
     export function got(): number { return new C().m(); }";

const APPEND_LOOP: &str = "const g: number[] = []; \
     export function got(): number { for (let i = 0; i < 3; i++) { g[g.length] = i; } \
     return g.length * 100 + g[2]; }";

const WRITE_PAST_END: &str = "const g: number[] = [1, 2, 3]; \
     export function got(): number { g[7] = 1; return g.length; }";

const WRITE_PAST_END_OPTIONAL: &str = "const g: (number | undefined)[] = [1, 2, 3]; \
     export function got(): number { g[7] = 1; return g.length; }";

const READ_PAST_END_PLAIN_ELEMENT: &str = "const g: number[] = [1, 2, 3]; \
     export function got(): number { return g[7] ?? -1; }";

const READ_PAST_END_OPTIONAL_ELEMENT: &str = "const g: (number | undefined)[] = [1, 2, 3]; \
     export function got(): number { return g[7] ?? -1; }";

const READ_PAST_END_LOCAL: &str = "export function got(): number { \
     const a: number[] = [1, 2, 3]; return a[5]; }";

const READ_EMPTY_GLOBAL: &str = "const g: number[] = []; \
     export function got(): number { return g[0]; }";

const READ_PAST_END_OPTIONAL_LOCAL: &str = "export function got(): number { \
     const a: number[] = []; const x: number | undefined = a[0]; return x ?? -1; }";

const READ_PAST_END_OPTIONAL_RETURN: &str = "function f(): number | undefined { \
     const a: number[] = []; return a[0]; } \
     export function got(): number { return f() ?? -1; }";

const LENGTH_EXTENSION: &str = "const g: number[] = [1]; g.length = 3; \
     export function got(): number { return Object.keys(g).length * 100 + g.length; }";

const LENGTH_RETRUNCATE_EXTENSION: &str = "const g: number[] = [1, 2, 3]; \
     g.length = 0; g.length = 3; \
     export function got(): number { return Object.keys(g).length * 100 + g.length; }";

const EXPLICIT_UNDEFINED_ELEMENT: &str = "const g: (number | undefined)[] = [1, undefined, 3]; \
     export function got(): number { return Object.keys(g).length * 100 + g.length; }";

const FOR_IN_DENSE: &str = "const g: number[] = [1, 2, 3]; \
     export function got(): number { let c = 0; for (const k in g) { c = c + 1; } return c; }";

const LENGTH_TRUNCATION: &str = "const g: number[] = [1, 2, 3]; g.length = 1; \
     export function got(): number { return g[0] * 10 + g.length; }";

#[test]
fn appending_at_the_length_extends_a_global_array() {
    let norm = run_ok("cr104_append_global", APPEND_GLOBAL, "39", true);
    assert!(
        norm.contains("__ts_aot_array_set("),
        "the write must go through the bounds-checked setter so `arr[arr.length]` appends; got:\n{norm}"
    );
}

#[test]
fn appending_at_the_length_extends_a_local_array() {
    run_ok("cr104_append_local", APPEND_LOCAL, "39", false);
}

#[test]
fn appending_at_the_length_extends_a_parameter_array() {
    run_ok("cr104_append_param", APPEND_PARAMETER, "39", false);
}

#[test]
fn appending_at_the_length_extends_a_captured_local() {
    run_ok("cr104_append_captured", APPEND_CAPTURED, "39", false);
}

#[test]
fn appending_at_the_length_extends_a_class_field_array() {
    run_ok("cr104_append_class_field", APPEND_CLASS_FIELD, "39", false);
}

#[test]
fn a_loop_can_append_through_the_length_index() {
    run_ok("cr104_append_loop", APPEND_LOOP, "302", true);
}

#[test]
fn an_index_write_past_the_end_is_refused_instead_of_panicking() {
    run_throws(
        "cr104_write_past_end",
        WRITE_PAST_END,
        "RangeError: the AOT array cannot assign index 7",
        true,
    );
}

#[test]
fn an_index_write_past_the_end_of_an_optional_element_array_is_refused() {
    run_throws(
        "cr104_write_past_end_opt",
        WRITE_PAST_END_OPTIONAL,
        "RangeError: the AOT array cannot assign index 7",
        true,
    );
}

#[test]
fn an_out_of_range_read_yields_undefined_for_a_non_optional_element() {
    run_ok(
        "cr104_read_past_end_plain",
        READ_PAST_END_PLAIN_ELEMENT,
        "-1",
        true,
    );
}

#[test]
fn an_out_of_range_read_yields_undefined_for_an_optional_element() {
    run_ok(
        "cr104_read_past_end_opt",
        READ_PAST_END_OPTIONAL_ELEMENT,
        "-1",
        true,
    );
}

#[test]
fn an_out_of_range_local_read_is_a_documented_range_error() {
    run_throws(
        "cr104_read_past_end_local",
        READ_PAST_END_LOCAL,
        "RangeError: the AOT array cannot read index 5 while its length is 3",
        false,
    );
}

#[test]
fn an_out_of_range_global_read_is_a_documented_range_error() {
    run_throws(
        "cr104_read_past_end_global",
        READ_EMPTY_GLOBAL,
        "RangeError: the AOT array cannot read index 0 while its length is 0",
        true,
    );
}

#[test]
fn an_out_of_range_read_assigned_to_an_optional_local_yields_undefined() {
    run_ok(
        "cr104_read_past_end_optional_local",
        READ_PAST_END_OPTIONAL_LOCAL,
        "-1",
        false,
    );
}

#[test]
fn an_out_of_range_read_returned_as_an_optional_yields_undefined() {
    run_ok(
        "cr104_read_past_end_optional_return",
        READ_PAST_END_OPTIONAL_RETURN,
        "-1",
        false,
    );
}

#[test]
fn a_length_extension_that_would_create_holes_is_refused() {
    run_throws(
        "cr104_length_extension",
        LENGTH_EXTENSION,
        "RangeError: the AOT array cannot extend to length 3",
        true,
    );
}

#[test]
fn retruncating_and_then_extending_a_length_is_refused() {
    run_throws(
        "cr104_length_retruncate",
        LENGTH_RETRUNCATE_EXTENSION,
        "RangeError: the AOT array cannot extend to length 3",
        true,
    );
}

#[test]
fn an_explicit_undefined_element_is_a_present_key() {
    run_ok(
        "cr104_explicit_undefined",
        EXPLICIT_UNDEFINED_ELEMENT,
        "303",
        true,
    );
}

#[test]
fn for_in_enumerates_a_dense_array() {
    run_ok("cr104_for_in_dense", FOR_IN_DENSE, "3", true);
}

#[test]
fn truncating_a_length_still_works() {
    run_ok("cr104_truncate", LENGTH_TRUNCATION, "11", true);
}
