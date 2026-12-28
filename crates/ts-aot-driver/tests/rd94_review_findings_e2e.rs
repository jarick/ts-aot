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

fn node_output(label: &str, source: &str, trailer: &str) -> std::process::Output {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_rd94_node_{}_{}_{}",
        std::process::id(),
        label,
        counter
    ));
    std::fs::create_dir_all(&dir).expect("create the node fixture directory");
    let file = dir.join("fixture.ts");
    std::fs::write(&file, format!("{source}\n{trailer}\n")).expect("write the node fixture");
    let output = std::process::Command::new("node")
        .arg("--experimental-strip-types")
        .arg(&file)
        .output()
        .expect("run node --experimental-strip-types");
    let _ = std::fs::remove_dir_all(&dir);
    output
}

fn node_lines(label: &str, source: &str, trailer: &str) -> Vec<String> {
    let output = node_output(label, source, trailer);
    assert!(
        output.status.success(),
        "{label}: node --experimental-strip-types must run the fixture;\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|line| line.trim().to_owned())
        .collect()
}

fn tla_call(package: &str, rust: &str) -> String {
    if rust.contains("__ts_aot_dispatch_ts_aot_tla_main") {
        format!("    {package}::__ts_aot_dispatch_ts_aot_tla_main(&ctx, &[]);\n")
    } else {
        String::new()
    }
}

fn main_that_prints_number(package: &str, rust: &str) -> String {
    let tla = tla_call(package, rust);
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\n\
         struct NoHost;\n\
         impl Host for NoHost {{}}\n\n\
         fn main() {{\n    \
         let host = NoHost;\n    \
         let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n\
         {tla}    \
         println!(\"{{}}\", {package}::got(&ctx));\n}}\n"
    )
}

fn main_that_prints_string(package: &str, rust: &str) -> String {
    let tla = tla_call(package, rust);
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\n\
         struct NoHost;\n\
         impl Host for NoHost {{}}\n\n\
         fn main() {{\n    \
         let host = NoHost;\n    \
         let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n\
         {tla}    \
         println!(\"{{}}\", {package}::got(&ctx).to_std_string_lossy());\n}}\n"
    )
}

fn main_that_prints_got_and_neg(package: &str, rust: &str) -> String {
    let tla = tla_call(package, rust);
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\n\
         struct NoHost;\n\
         impl Host for NoHost {{}}\n\n\
         fn main() {{\n    \
         let host = NoHost;\n    \
         let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n\
         {tla}    \
         println!(\"{{}}\", {package}::got(&ctx));\n    \
         println!(\"{{}}\", {package}::neg(&ctx));\n}}\n"
    )
}

fn assert_runs_like_node(
    label: &str,
    package: &str,
    source: &str,
    trailer: &str,
    main: fn(&str, &str) -> String,
) -> String {
    let expected = node_lines(label, source, trailer);
    let out = compile(source);
    assert!(
        !out.has_errors(),
        "{label}: the AOT compiler must accept this source; got {:?}",
        out.diagnostics
    );
    let rust = out.rust_source.expect("an accepted source must emit Rust");
    check_generated_crate(package, &rust);
    let stdout = run_generated_crate(package, &rust, &main(package, &rust));
    let printed: Vec<String> = stdout.lines().map(|line| line.trim().to_owned()).collect();
    assert_eq!(
        printed, expected,
        "{label}: the generated crate must print what node prints; rust:\n{rust}"
    );
    rust
}

const NUMBER_AFTER_BIGINT_SOURCE: &str = "\
export function b(): bigint { return 1n; } \
export function got(): string { return (5).toString() + \"|\" + (5).toFixed(2); }";

#[test]
fn bigint_method_dispatch_ignores_the_first_interned_type() {
    let rust = assert_runs_like_node(
        "rd94_bigint_first",
        "rd94bigfirst",
        NUMBER_AFTER_BIGINT_SOURCE,
        "console.log(got());",
        main_that_prints_string,
    );
    assert!(
        rust.contains("__ts_aot_number_to_string")
            && rust.contains("__ts_aot_number_to_fixed")
            && !rust.contains("__ts_aot_bigint_to_string"),
        "number methods must not be lowered as BigInt methods after BigInt is interned first;\n{rust}"
    );
}

#[test]
fn number_call_after_bigint_is_not_a_bigint_conversion() {
    let source = "\
export function b(): bigint { return 1n; } \
export function got(): number { return Number(5); }";
    assert_eq!(
        node_lines(
            "rd94_number_after_bigint",
            source,
            "console.log(String(got()));"
        ),
        vec!["5".to_owned()],
        "node must print 5 for Number(5)"
    );
    let out = compile(source);
    let rust = out.rust_source.expect("the source must emit Rust");
    assert!(
        !rust.contains("__ts_aot_bigint_to_number"),
        "Number(5) must not be lowered as a BigInt conversion after BigInt is interned first;\n{rust}"
    );
}

const BIGINT_OPERAND_SOURCE: &str = "\
function numOf(x: bigint): number { return 1; } \
export function got(): number { return numOf(1n) + 1; } \
export function neg(): number { return -!1n; }";

#[test]
fn bigint_operand_heuristics_do_not_capture_calls_or_booleans() {
    let rust = assert_runs_like_node(
        "rd94_bigint_operands",
        "rd94bigops",
        BIGINT_OPERAND_SOURCE,
        "console.log(got());\nconsole.log(neg());",
        main_that_prints_got_and_neg,
    );
    assert!(
        !rust.contains("__ts_aot_bigint_add") && !rust.contains("__ts_aot_bigint_neg"),
        "a number-returning call and a boolean negation must not use BigInt arithmetic;\n{rust}"
    );
}

const FOR_OF_STRING_BINDING_SOURCE: &str = "\
export function got(): number { let n = 0; for (const c of \"abc\") n = n + c.length; return n; }";

#[test]
fn for_of_string_literal_types_its_binding_as_a_string() {
    let rust = assert_runs_like_node(
        "rd94_for_of_string",
        "rd94forofstr",
        FOR_OF_STRING_BINDING_SOURCE,
        "console.log(String(got()));",
        main_that_prints_number,
    );
    assert!(
        rust.contains("__ts_aot_array_from_string") && rust.contains("__ts_aot_string_len"),
        "the loop binding must be typed as a string;\n{rust}"
    );
}

const OPTIONAL_STRING_END_SOURCE: &str = "\
export function sub(s: string, i: number | undefined): string { return s.substring(1, i); } \
export function sl(s: string, i: number | undefined): string { return s.slice(1, i); } \
export function subStart(s: string, i: number | undefined): string { return s.substring(i, 3); } \
export function slStart(s: string, i: number | undefined): string { return s.slice(i, 3); } \
export function subNull(s: string, i: number | null): string { return s.substring(1, i); } \
export function slNull(s: string, i: number | null): string { return s.slice(1, i); } \
export function got(): string { \
  return sub(\"abcdef\", undefined) + \"|\" + sl(\"abcdef\", undefined) + \"|\" + \
    subStart(\"abcdef\", undefined) + \"|\" + slStart(\"abcdef\", undefined) + \"|\" + \
    sub(\"abcdef\", 4) + \"|\" + sl(\"abcdef\", 4) + \"|\" + \
    subStart(\"abcdef\", 2) + \"|\" + slStart(\"abcdef\", 2) + \"|\" + \
    subNull(\"abcdef\", null) + \"|\" + slNull(\"abcdef\", null); \
}";

#[test]
fn optional_string_end_defaults_to_the_string_length() {
    let rust = assert_runs_like_node(
        "rd94_optional_end",
        "rd94optend",
        OPTIONAL_STRING_END_SOURCE,
        "console.log(got());",
        main_that_prints_string,
    );
    let compact: String = rust.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        compact.contains("Option::None=>i64::MAX"),
        "an optional end position must map None to the string length sentinel;\n{rust}"
    );
}

const BIGINT_CONSTRUCTOR_IDENTITY_SOURCE: &str = "\
export function a(): bigint { return BigInt(1n); } \
export function b(): bigint { return BigInt(1n + 2n); } \
export function c(x: bigint): bigint { return BigInt(x); } \
export function got(): string { return a().toString() + \"|\" + b().toString() + \"|\" + c(5n).toString(); }";

#[test]
fn bigint_constructor_is_the_identity_on_bigint_values() {
    let rust = assert_runs_like_node(
        "rd94_bigint_identity",
        "rd94bigid",
        BIGINT_CONSTRUCTOR_IDENTITY_SOURCE,
        "console.log(got());",
        main_that_prints_string,
    );
    assert!(
        !rust.contains("__ts_aot_bigint_invalid_bits"),
        "BigInt(bigint) must return the argument instead of the invalid fallback;\n{rust}"
    );
}

const FINALIZATION_REGISTRY_VALUE_SHADOW_SOURCE: &str = "\
const FinalizationRegistry = { n: 5 }; \
let y: typeof FinalizationRegistry; \
export function got(): number { return 1; }";

const FINALIZATION_REGISTRY_FUNCTION_SHADOW_SOURCE: &str = "\
function FinalizationRegistry(): number { return 1; } \
let y: typeof FinalizationRegistry; \
export function got(): number { return 1; }";

#[test]
fn finalization_registry_typeof_respects_value_shadowing() {
    for (label, package, source) in [
        (
            "rd94_finalization_const_shadow",
            "rd94finconst",
            FINALIZATION_REGISTRY_VALUE_SHADOW_SOURCE,
        ),
        (
            "rd94_finalization_function_shadow",
            "rd94finfn",
            FINALIZATION_REGISTRY_FUNCTION_SHADOW_SOURCE,
        ),
    ] {
        let out = compile(source);
        assert!(
            !out.has_errors(),
            "{label}: a value declaration named FinalizationRegistry must shadow the builtin; got {:?}",
            out.diagnostics
        );
        assert_runs_like_node(
            label,
            package,
            source,
            "console.log(String(got()));",
            main_that_prints_number,
        );
    }
}

const WEAK_OBJECT_INFERENCE_SOURCE: &str = "\
export function got(): number { \
  const a: number[] = [1]; \
  const ws = new WeakSet<number[]>(); \
  ws.add(a); \
  function fn(): number { return 1; } \
  const ws2 = new WeakSet<() => number>(); \
  ws2.add(fn); \
  const wr = new WeakRef(a); \
  return (ws.has(a) ? 1 : 0) + (ws2.has(fn) ? 2 : 0) + (wr.deref()[0] === 1 ? 4 : 0); \
}";

#[test]
fn weak_set_and_weak_ref_accept_non_struct_objects() {
    let rust = assert_runs_like_node(
        "rd94_weak_objects",
        "rd94weakobj",
        WEAK_OBJECT_INFERENCE_SOURCE,
        "console.log(String(got()));",
        main_that_prints_number,
    );
    assert!(
        rust.contains("__ts_aot_weak_set_new") && rust.contains("__ts_aot_weak_ref_new"),
        "WeakSet<number[]> and unannotated new WeakRef(array) must lower to the weak helpers;\n{rust}"
    );
}

const BUILTIN_SHADOW_SOURCE: &str = "\
function BigInt(x: number): number { return x + 1; } \
function Number(x: bigint): number { return 7; } \
export function got(): number { return BigInt(2) * 10 + Number(1n); }";

const BIGINT_STATIC_SHADOW_SOURCE: &str = "\
class BigInt { static asIntN(a: bigint, b: bigint): number { return 9; } } \
export function got(): number { return BigInt.asIntN(8n, 1n); }";

#[test]
fn builtin_dispatch_respects_user_value_shadowing() {
    let rust = assert_runs_like_node(
        "rd94_builtin_shadow",
        "rd94shadow",
        BUILTIN_SHADOW_SOURCE,
        "console.log(String(got()));",
        main_that_prints_number,
    );
    assert!(
        !rust.contains("__ts_aot_bigint_from_number")
            && !rust.contains("__ts_aot_bigint_to_number"),
        "shadowed BigInt/Number calls must not lower to the BigInt runtime helpers;\n{rust}"
    );
    let rust = assert_runs_like_node(
        "rd94_bigint_static_shadow",
        "rd94staticshadow",
        BIGINT_STATIC_SHADOW_SOURCE,
        "console.log(String(got()));",
        main_that_prints_number,
    );
    assert!(
        !rust.contains("__ts_aot_bigint_as_int_n"),
        "a shadowed BigInt.asIntN must call the user method;\n{rust}"
    );
}

const OPTIONAL_RECEIVER_METHOD_SOURCE: &str = "\
function maybe(): number | undefined { return undefined; } \
export function absent(): string { try { return \"a\".codePointAt(5).toString(); } catch (e) { return e + \"\"; } } \
export function present(): string { return \"a\".codePointAt(0).toString(); } \
export function absentFixed(): string { try { return maybe().toFixed(2); } catch (e) { return e + \"\"; } } \
export function got(): string { return absent() + \"|\" + present() + \"|\" + absentFixed(); }";

#[test]
fn optional_receiver_method_calls_throw_a_type_error_instead_of_unwrapping() {
    let rust = assert_runs_like_node(
        "rd94_optional_receiver",
        "rd94optrecv",
        OPTIONAL_RECEIVER_METHOD_SOURCE,
        "console.log(got());",
        main_that_prints_string,
    );
    assert!(
        rust.contains("TypeError: Cannot read properties of undefined (reading 'toString')")
            && rust.contains("TypeError: Cannot read properties of undefined (reading 'toFixed')"),
        "a missing optional receiver must raise the JavaScript TypeError;\n{rust}"
    );
}
