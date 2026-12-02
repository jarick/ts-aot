use std::fmt::Write as _;

use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};
use ts_aot_test_support::run_generated_crate_output;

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

fn node_values(label: &str, source: &str, funcs: &[&str]) -> String {
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_rd7_array_elision_{}_{label}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("create the node fixture directory");
    let file = dir.join("fixture.ts");
    let mut body = String::new();
    for name in funcs {
        let _ = writeln!(body, "console.log(\"{name}=\" + {name}());");
    }
    std::fs::write(&file, format!("{source}\n{body}")).expect("write the node fixture");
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

fn main_that_prints(package: &str, rust: &str, funcs: &[&str]) -> String {
    let tla_call = if rust.contains("__ts_aot_dispatch_ts_aot_tla_main") {
        format!("    {package}::__ts_aot_dispatch_ts_aot_tla_main(&ctx, &[]);\n")
    } else {
        String::new()
    };
    let prints = {
        let mut prints = String::new();
        for name in funcs {
            let _ = writeln!(
                prints,
                "    println!(\"{name}={{}}\", {package}::{name}(&ctx));"
            );
        }
        prints
    };
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\n\
         struct NoHost;\n\
         impl Host for NoHost {{}}\n\n\
         fn main() {{\n    \
         let host = NoHost;\n    \
         let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n\
         {tla_call}{prints}}}\n"
    )
}

fn assert_matches_node(label: &str, package: &str, source: &str, funcs: &[&str]) {
    let expected = node_values(label, source, funcs);
    let out = compile(source);
    assert!(
        !out.has_errors(),
        "{label}: node accepts this source, so the AOT compiler must accept it too; got {:?}",
        out.diagnostics
    );
    let rust = out
        .rust_source
        .expect("emit-rust must populate rust_source");
    let output =
        run_generated_crate_output(package, &rust, &main_that_prints(package, &rust, funcs));
    assert!(
        output.status.success(),
        "{label}: the generated crate must build and run;\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let actual = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    assert_eq!(
        actual, expected,
        "{label}: the generated crate must print what node --experimental-strip-types prints"
    );
}

fn assert_refused(source: &str, code: &str, needle: &str) {
    let out = compile(source);
    let found = out
        .diagnostics
        .iter()
        .any(|d| d.code.as_str() == code && d.message.contains(needle));
    assert!(
        found,
        "expected a {code} diagnostic containing {needle:?}; got {:?}",
        out.diagnostics
    );
    assert!(
        out.rust_source.is_none(),
        "a refused source must not emit Rust; got:\n{}",
        out.rust_source.unwrap_or_default()
    );
}

const ELIDED_WITH_KEYS: &str = "export function got(): number { \
     const a: (number | undefined)[] = [1, , 3]; \
     return Object.keys(a).length * 100 + a.length; }";

const ELIDED_UNANNOTATED: &str = "export function got(): number { \
     const a = [1, , 3]; return Object.keys(a).length * 100 + a.length; }";

const ELIDED_DENSE_ANNOTATION: &str = "export function got(): number { \
     const a: number[] = [1, , 3]; return Object.keys(a).length * 100 + a.length; }";

const ELIDED_TRAILING: &str = "export function got(): number { \
     const a: (number | undefined)[] = [1, , ]; \
     return Object.keys(a).length * 100 + a.length; }";

const ELIDED_ONLY_HOLES: &str = "export function got(): number { \
     const a: (number | undefined)[] = [, ,]; \
     return Object.keys(a).length * 100 + a.length; }";

const ELIDED_LEADING: &str = "export function got(): number { \
     const a: (number | undefined)[] = [, 2]; return a.length; }";

const ELIDED_AFTER_SPREAD: &str = "export function got(): number { \
     const a = [...[1, 2], , 3]; return Object.keys(a).length * 100 + a.length; }";

const ELIDED_BEFORE_SPREAD: &str = "export function got(): number { \
     const a = [, ...[1, 2]]; return a.length; }";

const ELIDED_IN_SPREAD_PARAMETER: &str = "function f(a: number[]): number[] { return [...a, , 1]; } \
     export function got(): number { return f([1, 2]).length; }";

const EXPLICIT_UNDEFINED: &str = "export function got(): number { \
     const a: (number | undefined)[] = [1, undefined, 3]; \
     return Object.keys(a).length * 100 + a.length; }";

const DENSE_BATTERY: &str = "\
     export function keys(): number { const a: number[] = [1, 2, 3]; return Object.keys(a).length; }\n\
     export function len(): number { const a: number[] = [1, 2, 3]; return a.length; }\n\
     export function index(): number { const a: number[] = [1, 2, 3]; return a[1] ?? -1; }\n\
     export function forof(): number { const a: number[] = [1, 2, 3]; \
     let s = 0; for (const x of a) { s = s + (x ?? 0); } return s; }\n\
     export function forin(): number { const a: number[] = [1, 2, 3]; \
     let c = 0; for (const k in a) { c = c + 1; } return c; }\n\
     export function spread(): number { const a: number[] = [1, 2, 3]; return [...a].length; }";

const UNDEFINED_BATTERY: &str = "\
     export function keys(): number { const a: (number | undefined)[] = [1, undefined, 3]; \
     return Object.keys(a).length; }\n\
     export function len(): number { const a: (number | undefined)[] = [1, undefined, 3]; \
     return a.length; }\n\
     export function index(): number { const a: (number | undefined)[] = [1, undefined, 3]; \
     return a[1] ?? -1; }\n\
     export function forof(): number { const a: (number | undefined)[] = [1, undefined, 3]; \
     let s = 0; for (const x of a) { s = s + (x ?? 0); } return s; }\n\
     export function forin(): number { const a: (number | undefined)[] = [1, undefined, 3]; \
     let c = 0; for (const k in a) { c = c + 1; } return c; }\n\
     export function spread(): number { const a: (number | undefined)[] = [1, undefined, 3]; \
     return [...a].length; }";

#[test]
fn an_elided_element_is_refused_instead_of_becoming_an_undefined_element() {
    assert_eq!(
        node_values("elided_opt", ELIDED_WITH_KEYS, &["got"]),
        "got=203"
    );
    assert_refused(ELIDED_WITH_KEYS, "E0500", "array elision");
}

#[test]
fn an_unannotated_elided_literal_is_refused_by_the_elision_diagnostic() {
    assert_eq!(
        node_values("elided_unannotated", ELIDED_UNANNOTATED, &["got"]),
        "got=203"
    );
    assert_refused(ELIDED_UNANNOTATED, "E0500", "array elision");
}

#[test]
fn a_dense_annotated_elided_literal_is_refused() {
    assert_eq!(
        node_values("elided_dense_annotation", ELIDED_DENSE_ANNOTATION, &["got"]),
        "got=203"
    );
    assert_refused(ELIDED_DENSE_ANNOTATION, "E0500", "array elision");
}

#[test]
fn a_trailing_elision_is_refused() {
    assert_eq!(
        node_values("elided_trailing", ELIDED_TRAILING, &["got"]),
        "got=102"
    );
    assert_refused(ELIDED_TRAILING, "E0500", "array elision");
}

#[test]
fn a_literal_of_only_holes_is_refused() {
    assert_eq!(
        node_values("elided_only_holes", ELIDED_ONLY_HOLES, &["got"]),
        "got=2"
    );
    assert_refused(ELIDED_ONLY_HOLES, "E0500", "array elision");
}

#[test]
fn a_leading_elision_is_refused() {
    assert_eq!(
        node_values("elided_leading", ELIDED_LEADING, &["got"]),
        "got=2"
    );
    assert_refused(ELIDED_LEADING, "E0500", "array elision");
}

#[test]
fn an_elision_after_a_spread_is_refused() {
    assert_eq!(
        node_values("elided_after_spread", ELIDED_AFTER_SPREAD, &["got"]),
        "got=304"
    );
    assert_refused(ELIDED_AFTER_SPREAD, "P0026", "elision");
}

#[test]
fn an_elision_before_a_spread_is_refused() {
    assert_eq!(
        node_values("elided_before_spread", ELIDED_BEFORE_SPREAD, &["got"]),
        "got=3"
    );
    assert_refused(ELIDED_BEFORE_SPREAD, "P0026", "elision");
}

#[test]
fn an_elision_in_a_spread_literal_over_a_parameter_is_refused() {
    assert_eq!(
        node_values(
            "elided_spread_parameter",
            ELIDED_IN_SPREAD_PARAMETER,
            &["got"]
        ),
        "got=4"
    );
    assert_refused(ELIDED_IN_SPREAD_PARAMETER, "P0026", "elision");
}

#[test]
fn an_explicit_undefined_element_is_a_present_key() {
    assert_matches_node(
        "explicit_undefined",
        "rd7_explicit_undefined",
        EXPLICIT_UNDEFINED,
        &["got"],
    );
    let out = compile(EXPLICIT_UNDEFINED);
    let rust = out
        .rust_source
        .expect("emit-rust must populate rust_source");
    assert!(
        !rust.contains("__ts_aot_array_hole"),
        "an explicit `undefined` element must not be lowered as a hole; got:\n{rust}"
    );
}

#[test]
fn a_dense_literal_keeps_keys_length_index_for_of_for_in_and_spread() {
    assert_matches_node(
        "dense_battery",
        "rd7_dense_battery",
        DENSE_BATTERY,
        &["keys", "len", "index", "forof", "forin", "spread"],
    );
}

#[test]
fn an_explicit_undefined_literal_keeps_keys_length_index_for_of_for_in_and_spread() {
    assert_matches_node(
        "undefined_battery",
        "rd7_undefined_battery",
        UNDEFINED_BATTERY,
        &["keys", "len", "index", "forof", "forin", "spread"],
    );
}
