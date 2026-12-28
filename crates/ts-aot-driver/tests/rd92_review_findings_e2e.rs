use std::fmt::Write as _;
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
        "ts_aot_rd92_node_{}_{}_{}",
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

fn main_that_prints_number(package: &str) -> String {
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\n\
         struct NoHost;\n\
         impl Host for NoHost {{}}\n\n\
         fn main() {{\n    \
         let host = NoHost;\n    \
         let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    \
         println!(\"{{}}\", {package}::got(&ctx));\n}}\n"
    )
}

fn main_that_prints_string(package: &str) -> String {
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\n\
         struct NoHost;\n\
         impl Host for NoHost {{}}\n\n\
         fn main() {{\n    \
         let host = NoHost;\n    \
         let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    \
         println!(\"{{}}\", {package}::got(&ctx).to_std_string_lossy());\n}}\n"
    )
}

fn main_that_prints_bigints(package: &str, names: &[&str]) -> String {
    let mut body = String::new();
    for name in names {
        writeln!(
            body,
            "    println!(\"{{}}\", ts_aot_runtime::__ts_aot_bigint_to_string(&{package}::{name}(&ctx), None));"
        )
        .expect("write bigint print");
    }
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\n\
         struct NoHost;\n\
         impl Host for NoHost {{}}\n\n\
         fn main() {{\n    \
         let host = NoHost;\n    \
         let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n\
         {body}}}\n"
    )
}

fn assert_runs_like_node(
    label: &str,
    package: &str,
    source: &str,
    main: &str,
    trailer: &str,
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
    let stdout = run_generated_crate(package, &rust, main);
    let printed: Vec<String> = stdout.lines().map(|line| line.trim().to_owned()).collect();
    assert_eq!(
        printed, expected,
        "{label}: the generated crate must print what node prints; rust:\n{rust}"
    );
    rust
}

fn assert_refused_with_e0500(label: &str, source: &str) {
    let out = compile(source);
    let errors: Vec<(&str, &str)> = out
        .diagnostics
        .errors()
        .map(|diagnostic| (diagnostic.code.as_str(), diagnostic.message.as_str()))
        .collect();
    assert!(
        errors.iter().any(|(code, message)| {
            *code == "E0500"
                && message.contains("FinalizationRegistry")
                && message.contains("not supported")
        }),
        "{label}: referencing FinalizationRegistry as a value must produce E0500; got {errors:?}"
    );
    assert!(
        out.rust_source.is_none(),
        "{label}: a refused FinalizationRegistry reference must not emit Rust"
    );
}

fn assert_refused_with_e0406(label: &str, source: &str, needle: &str) {
    let out = compile(source);
    let errors: Vec<(&str, &str)> = out
        .diagnostics
        .errors()
        .map(|diagnostic| (diagnostic.code.as_str(), diagnostic.message.as_str()))
        .collect();
    assert!(
        errors
            .iter()
            .any(|(code, message)| *code == "E0406" && message.contains(needle)),
        "{label}: the compiler must refuse this source with E0406 ({needle}); got {errors:?}"
    );
    assert!(
        out.rust_source.is_none(),
        "{label}: a refused source must not emit Rust"
    );
}

const BIGINT_LITERAL_SOURCE: &str = "\
export function ctor_true(): bigint { return BigInt(true); } \
export function ctor_false(): bigint { return BigInt(false); } \
export function ctor_string(): bigint { return BigInt(\"12\"); } \
export function ctor_neg(): bigint { return BigInt(-5); } \
export function as_int_bool(): bigint { return BigInt.asIntN(8, true); } \
export function as_uint_bool(): bigint { return BigInt.asUintN(8, false); } \
export function as_int_cmp(): bigint { return BigInt.asIntN(8, 1n < 2n); } \
export function as_int_string_bits(): bigint { return BigInt.asIntN(\"64\", 1n); } \
export function as_int_string_value(): bigint { return BigInt.asIntN(8, \"5\"); } \
export function as_int_bool_bits(): bigint { return BigInt.asIntN(true, 1n); }";

const BIGINT_LITERAL_NAMES: &[&str] = &[
    "ctor_true",
    "ctor_false",
    "ctor_string",
    "ctor_neg",
    "as_int_bool",
    "as_uint_bool",
    "as_int_cmp",
    "as_int_string_bits",
    "as_int_string_value",
    "as_int_bool_bits",
];

#[test]
fn bigint_literal_arguments_match_node() {
    let mut trailer = String::new();
    for name in BIGINT_LITERAL_NAMES {
        writeln!(trailer, "console.log(String({name}()));").expect("write node print");
    }
    let rust = assert_runs_like_node(
        "rd92_bigint_literals",
        "rd92bigint",
        BIGINT_LITERAL_SOURCE,
        &main_that_prints_bigints("rd92bigint", BIGINT_LITERAL_NAMES),
        &trailer,
    );
    assert!(
        !rust.contains("& true") && !rust.contains("from_number ((true)"),
        "boolean BigInt arguments must be converted, not passed as `&true`;\n{rust}"
    );
}

const FOR_OF_STRING_SOURCE: &str = "\
export function head(): number { return 0; } \
export function got(): number { let r = 0; for (const c of \"abc\") { r = r + 1; } return r; }";

#[test]
fn for_of_string_literal_ignores_the_first_interned_type() {
    let rust = assert_runs_like_node(
        "rd92_for_of_string",
        "rd92forof",
        FOR_OF_STRING_SOURCE,
        &main_that_prints_number("rd92forof"),
        "console.log(String(got()));",
    );
    assert!(
        rust.contains("__ts_aot_array_from_string"),
        "for-of over a string literal must lower through ArrayFromString;\n{rust}"
    );
    let compact: String = rust.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        !compact.contains("for__for_of_1ints_aot_runtime::JsString::from"),
        "for-of must not iterate a JsString directly;\n{rust}"
    );
}

const EXPLICIT_UNDEFINED_SOURCE: &str = "\
export function got(): string { \
  const s = \"abcdef\"; \
  let out = \"\"; \
  out = out + s.slice(1, undefined) + \"|\"; \
  out = out + s.slice(undefined, 2) + \"|\"; \
  out = out + s.slice(undefined, undefined) + \"|\"; \
  out = out + s.substring(1, undefined) + \"|\"; \
  out = out + s.substring(undefined, 2) + \"|\"; \
  out = out + s.substring(undefined, undefined) + \"|\"; \
  out = out + s.charAt(undefined) + \"|\"; \
  out = out + s.charCodeAt(undefined).toString() + \"|\"; \
  out = out + (s.codePointAt(undefined) ?? -1).toString() + \"|\"; \
  out = out + s.indexOf(\"c\", undefined).toString() + \"|\"; \
  out = out + s.normalize(undefined) + \"|\"; \
  out = out + s.toLocaleUpperCase(undefined); \
  return out; \
}";

#[test]
fn explicit_undefined_string_indices_use_the_defaults() {
    assert_runs_like_node(
        "rd92_explicit_undefined",
        "rd92undefined",
        EXPLICIT_UNDEFINED_SOURCE,
        &main_that_prints_string("rd92undefined"),
        "console.log(got());",
    );
}

const BIGINT_RESULT_SOURCE: &str = "\
export function nested(): bigint { return BigInt.asIntN(8, BigInt.asIntN(8, 255n)); } \
export function local_add(): bigint { const x = BigInt.asIntN(8, 255n); return x + 1n; } \
export function ctor_add(): bigint { const x = BigInt(5); return x + 1n; }";

const BIGINT_RESULT_NAMES: &[&str] = &["nested", "local_add", "ctor_add"];

#[test]
fn bigint_results_are_typed_for_locals_and_nested_calls() {
    let mut trailer = String::new();
    for name in BIGINT_RESULT_NAMES {
        writeln!(trailer, "console.log(String({name}()));").expect("write node print");
    }
    let rust = assert_runs_like_node(
        "rd92_bigint_results",
        "rd92bigres",
        BIGINT_RESULT_SOURCE,
        &main_that_prints_bigints("rd92bigres", BIGINT_RESULT_NAMES),
        &trailer,
    );
    assert!(
        !rust.contains("__ts_aot_bigint_invalid_bits"),
        "nested BigInt statics must not emit the invalid-bits fallback;\n{rust}"
    );
}

const NUMBER_RESULT_SOURCE: &str = "\
export function upper_fixed(): string { return (1.5).toFixed(2).toUpperCase(); } \
export function formats(): string { \
  const n = 1.5; \
  return n.toExponential(2) + \"|\" + n.toPrecision(3) + \"|\" + n.toString(); \
} \
export function got(): string { return upper_fixed() + \"|\" + formats(); }";

#[test]
fn number_method_results_are_typed_as_strings() {
    assert_runs_like_node(
        "rd92_number_methods",
        "rd92numfmt",
        NUMBER_RESULT_SOURCE,
        &main_that_prints_string("rd92numfmt"),
        "console.log(got());",
    );
}

const WEAK_TYPE_SOURCE: &str = "\
export function head(): number { return 1; } \
export function head2(): string { return \"x\"; } \
export function weak_set_bad(w: WeakSet<number>): number { return 1; } \
export function weak_ref_bad(w: WeakRef<number>): number { return 1; } \
export function weak_map_bad(w: WeakMap<number, i64>): number { return 1; }";

#[test]
fn weak_type_arguments_reject_a_real_first_interned_type() {
    let out = compile(WEAK_TYPE_SOURCE);
    let codes: Vec<(&str, &str)> = out
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.code.as_str() == "E0403")
        .map(|diagnostic| (diagnostic.code.as_str(), diagnostic.message.as_str()))
        .collect();
    for needle in ["WeakSet<T>", "WeakRef<T>", "WeakMap<K, V>"] {
        assert!(
            codes
                .iter()
                .any(|(_, message)| message.contains(needle) && message.contains("Some(F64)")),
            "weak type arguments must reject the first-interned number type ({needle}); got {codes:?}"
        );
    }
}

const WEAK_INITIALIZER_SOURCE: &str = "\
class K { n: number = 0; } \
export function got(): number { \
  const a = new K(); \
  const ws: WeakSet<K> = new WeakSet<K>([a]); \
  return ws.has(a) ? 1 : 0; \
}";

#[test]
fn weak_set_iterable_initializer_is_refused() {
    let sketch = node_lines(
        "rd92_weak_initializer_node",
        WEAK_INITIALIZER_SOURCE,
        "console.log(String(got()));",
    );
    assert_eq!(sketch, vec!["1".to_owned()]);
    assert_refused_with_e0406(
        "rd92_weak_initializer",
        WEAK_INITIALIZER_SOURCE,
        "WeakSet constructor iterable initializer",
    );
}

const WEAK_UNANNOTATED_SOURCE: &str = "\
class K { n: number = 0; } \
export function set_explicit(): number { \
  const k = new K(); \
  const ws = new WeakSet<K>(); \
  ws.add(k); \
  return ws.has(k) ? 1 : 0; \
} \
export function ref_explicit(): number { \
  const k = new K(); \
  k.n = 7; \
  const wr = new WeakRef<K>(k); \
  return wr.deref().n; \
} \
export function ref_inferred(): number { \
  const k = new K(); \
  k.n = 9; \
  const wr = new WeakRef(k); \
  return wr.deref().n; \
} \
export function got(): number { return set_explicit() * 1000 + ref_explicit() * 100 + ref_inferred(); }";

#[test]
fn unannotated_weak_set_and_weak_ref_calls_get_result_types() {
    let rust = assert_runs_like_node(
        "rd92_weak_unannotated",
        "rd92weaknew",
        WEAK_UNANNOTATED_SOURCE,
        &main_that_prints_number("rd92weaknew"),
        "console.log(String(got()));",
    );
    assert!(
        rust.contains("__ts_aot_weak_set_new")
            && rust.contains("__ts_aot_weak_ref_new")
            && rust.contains("__ts_aot_weak_ref_deref"),
        "unannotated weak builtins must lower to the weak runtime helpers;\n{rust}"
    );
}

const FINALIZATION_ALIAS_SOURCE: &str = "\
type FinalizationRegistry = number; \
export function got(): number { const x = FinalizationRegistry; return 1; }";

const FINALIZATION_INTERFACE_SOURCE: &str = "\
interface FinalizationRegistry { n: number; } \
export function got(): number { const x = FinalizationRegistry; return 1; }";

const FINALIZATION_HERITAGE_SOURCE: &str = "\
export class X extends FinalizationRegistry {} \
export function got(): number { return 1; }";

const FINALIZATION_TYPEOF_SOURCE: &str = "\
export function got(): number { let x: typeof FinalizationRegistry; return 1; }";

#[test]
fn finalization_registry_refusal_survives_type_only_declarations() {
    assert_refused_with_e0500("rd92_finalization_alias", FINALIZATION_ALIAS_SOURCE);
    assert_refused_with_e0500("rd92_finalization_interface", FINALIZATION_INTERFACE_SOURCE);
    assert_refused_with_e0500("rd92_finalization_heritage", FINALIZATION_HERITAGE_SOURCE);
    assert_refused_with_e0500("rd92_finalization_typeof", FINALIZATION_TYPEOF_SOURCE);
}

const FINALIZATION_VALUE_SHADOW_SOURCE: &str = "\
class FinalizationRegistry { n: number = 0; } \
export function got(): number { const x = new FinalizationRegistry(); x.n = 3; return x.n; }";

#[test]
fn finalization_registry_value_declaration_still_shadows_the_builtin() {
    assert_runs_like_node(
        "rd92_finalization_shadow",
        "rd92finshadow",
        FINALIZATION_VALUE_SHADOW_SOURCE,
        &main_that_prints_number("rd92finshadow"),
        "console.log(String(got()));",
    );
}

const CODE_POINT_SOURCE: &str = "\
export function absent_or_minus_one(): number { return \"a\".codePointAt(5) ?? -1; } \
export function is_undefined(): boolean { return \"a\".codePointAt(5) === undefined; } \
export function negative(): number { return \"a\".codePointAt(-1) ?? -7; } \
export function ascii(): number { return \"a\".codePointAt(0) ?? -1; } \
export function astral(): number { return \"a\\u{1F600}b\".codePointAt(1) ?? -1; } \
export function low_surrogate(): number { return \"a\\u{1F600}b\".codePointAt(2) ?? -1; } \
export function got(): string { \
  return absent_or_minus_one().toString() + \"|\" + (is_undefined() ? \"true\" : \"false\") + \"|\" + negative().toString() + \"|\" + ascii().toString() + \"|\" + astral().toString() + \"|\" + low_surrogate().toString(); \
}";

const LONE_SURROGATE_THROW_SOURCE: &str = r#"
export function got(): string {
  const lone: string = JSON.parse<string>("\"\\uD800\"");
  try { throw "a" + lone + "b"; } catch (e: string) { return e.charCodeAt(1).toString(16) + ":" + e.length.toString(); }
}
"#;

#[test]
fn throw_catch_preserves_lone_surrogates_like_node() {
    assert_runs_like_node(
        "rd92_lone_surrogate_throw",
        "rd92surrogate",
        LONE_SURROGATE_THROW_SOURCE,
        &main_that_prints_string("rd92surrogate"),
        "console.log(got());",
    );
}

const BIGINT_PARSE_ERROR_SOURCE: &str = r#"
export function got(): string {
  try { BigInt("abc"); return "no"; } catch (e: string) { return e + ""; }
}
"#;

#[test]
fn bigint_parse_error_is_catchable_as_a_node_syntax_error() {
    assert_runs_like_node(
        "rd92_bigint_parse_error",
        "rd92biginterror",
        BIGINT_PARSE_ERROR_SOURCE,
        &main_that_prints_string("rd92biginterror"),
        "console.log(got());",
    );
}

const JSON_SURROGATE_ROUNDTRIP_SOURCE: &str = r#"
export function got(): string {
  const original: string = JSON.parse<string>("\"\\uD800\"");
  const encoded: string = JSON.stringify(original);
  const decoded: string = JSON.parse<string>(encoded);
  return decoded.charCodeAt(0).toString(16) + ":" + decoded.length.toString();
}
"#;

#[test]
fn json_parse_string_round_trips_a_stringified_lone_surrogate_like_node() {
    assert_runs_like_node(
        "rd92_json_surrogate",
        "rd92jsonsurrogate",
        JSON_SURROGATE_ROUNDTRIP_SOURCE,
        &main_that_prints_string("rd92jsonsurrogate"),
        "console.log(got());",
    );
}

const BIGINT_INVALID_BITS_SOURCE: &str = r#"
export function got(): string {
  try { BigInt.asIntN(8n, 5n); return "no"; } catch (e: string) { return e + ""; }
}
"#;

const BIGINT_INVALID_VALUE_SOURCE: &str = r#"
export function got(): string {
  try { BigInt.asIntN(8, 5); return "no"; } catch (e: string) { return e + ""; }
}
"#;

const BIGINT_RADIX_ERROR_SOURCE: &str = r#"
export function got(): string {
  try { return (5n).toString(1); } catch (e: string) { return e + ""; }
}
"#;

#[test]
fn bigint_invalid_bits_reports_node_type_error_text() {
    assert_runs_like_node(
        "rd92_bigint_invalid_bits",
        "rd92bigintbits",
        BIGINT_INVALID_BITS_SOURCE,
        &main_that_prints_string("rd92bigintbits"),
        "console.log(got());",
    );
}

#[test]
fn bigint_invalid_value_reports_node_type_error_text() {
    assert_runs_like_node(
        "rd92_bigint_invalid_value",
        "rd92bigintvalue",
        BIGINT_INVALID_VALUE_SOURCE,
        &main_that_prints_string("rd92bigintvalue"),
        "console.log(got());",
    );
}

#[test]
fn bigint_to_string_radix_reports_node_range_error_text() {
    assert_runs_like_node(
        "rd92_bigint_radix",
        "rd92bigintradix",
        BIGINT_RADIX_ERROR_SOURCE,
        &main_that_prints_string("rd92bigintradix"),
        "console.log(got());",
    );
}

#[test]
fn code_point_at_returns_an_optional_value() {
    let rust = assert_runs_like_node(
        "rd92_code_point_at",
        "rd92codepoint",
        CODE_POINT_SOURCE,
        &main_that_prints_string("rd92codepoint"),
        "console.log(got());",
    );
    assert!(
        rust.contains("Option < f64 >") || rust.contains("Option<f64>"),
        "codePointAt must produce an optional f64;\n{rust}"
    );
}
