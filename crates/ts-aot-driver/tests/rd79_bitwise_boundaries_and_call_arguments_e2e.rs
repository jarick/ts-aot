use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};
use ts_aot_test_support::{check_generated_crate, run_generated_crate, run_generated_crate_output};

static NODE_COUNTER: AtomicU64 = AtomicU64::new(0);

struct NodeFixtureDirectory(std::path::PathBuf);

impl Drop for NodeFixtureDirectory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn compile(source: &str) -> DriverOutput {
    Driver::new().compile_source(
        "test.ts",
        source,
        &CompileOptions {
            emit: EmitStage::Crate,
            module: true,
        },
    )
}

fn emitted(source: &str) -> String {
    let out = compile(source);
    assert!(
        !out.has_errors(),
        "the source must compile through the full pipeline; got {:?}",
        out.diagnostics
    );
    out.rust_source
        .expect("emit-crate must populate rust_source")
}

fn compact(rust: &str) -> String {
    rust.chars().filter(|c| !c.is_whitespace()).collect()
}

fn node_prints(label: &str, source: &str) -> String {
    node_prints_call(label, source, "got()")
}

fn node_prints_call(label: &str, source: &str, call: &str) -> String {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_rd79_node_{}_{}_{}",
        std::process::id(),
        label,
        counter
    ));
    std::fs::create_dir_all(&dir).expect("create the node fixture directory");
    let _directory = NodeFixtureDirectory(dir.clone());
    let file = dir.join("fixture.ts");
    std::fs::write(&file, format!("{source}\nconsole.log(String({call}));\n"))
        .expect("write the node fixture");
    let output = std::process::Command::new("node")
        .arg("--experimental-strip-types")
        .arg(&file)
        .output()
        .expect("run node --experimental-strip-types");
    assert!(
        output.status.success(),
        "{label}: node --experimental-strip-types must run the fixture;\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn sync_main(package: &str) -> String {
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\nstruct NoHost;\nimpl Host for NoHost {{}}\n\n\
         fn main() {{\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    \
         println!(\"{{}}\", {package}::got(&ctx));\n}}\n"
    )
}

#[track_caller]
fn assert_matches_node(label: &str, source: &str, expected: &str) -> String {
    let node = node_prints(label, source);
    assert_eq!(
        node, expected,
        "{label}: the node oracle must produce the fixture's documented value"
    );
    let rust = emitted(source);
    check_generated_crate(label, &rust);
    let stdout = run_generated_crate(label, &rust, &sync_main(label));
    assert_eq!(
        stdout.trim(),
        node,
        "{label}: the generated crate must print what node --experimental-strip-types prints; \
         rust:\n{rust}"
    );
    rust
}

#[track_caller]
fn assert_refused(label: &str, source: &str, code: &str) -> DriverOutput {
    let out = compile(source);
    assert!(
        out.has_errors(),
        "{label}: the source must be refused; got {:?}",
        out.diagnostics
    );
    assert!(
        out.rust_source.is_none(),
        "{label}: a refused source must not emit a crate; got:\n{:?}",
        out.rust_source
    );
    assert!(
        out.diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code.as_str() == code),
        "{label}: the refusal must be reported as {code}; got {:?}",
        out.diagnostics
    );
    out
}

fn generator_prelude() -> &'static str {
    "function* gen(x: number): Generator<number> { yield x; }\n"
}

const DECLARED_INTEGER_PLACE_OPERATORS: &[(&str, &str)] = &[
    ("bitor_compound", "n |= v;"),
    ("bitand_compound", "n &= v;"),
    ("bitxor_compound", "n ^= v;"),
    ("shl_compound", "n <<= v;"),
    ("shr_compound", "n >>= v;"),
    ("ushr_compound", "n >>>= v;"),
    ("bitor_plain", "n = n | v;"),
    ("bitand_plain", "n = n & v;"),
    ("bitxor_plain", "n = n ^ v;"),
    ("or_zero_plain", "n = v | 0;"),
];

const INFERRED_INTEGER_PLACE_OPERATORS: &[(&str, &str)] = &[
    ("bitor_compound", "n |= v;"),
    ("bitand_compound", "n &= v;"),
    ("shl_compound", "n <<= v;"),
    ("ushr_compound", "n >>>= v;"),
    ("bitor_plain", "n = n | v;"),
    ("or_zero_plain", "n = v | 0;"),
];

fn declared_integer_place_source(body: &str) -> String {
    format!(
        "{}export function got(): i64 {{ let n: i64 = 0; for (const v of gen(1.5)) {{ {body} }} return n; }}\n",
        generator_prelude()
    )
}

fn inferred_integer_place_source(body: &str) -> String {
    format!(
        "{}export function got(): i64 {{ let n = 0; for (const v of gen(1.5)) {{ {body} }} return n; }}\n",
        generator_prelude()
    )
}

fn arithmetic_update_source(body: &str) -> String {
    format!(
        "{}export function got(): i64 {{ let n: i64 = 0; for (const v of gen(1.5)) {{ {body} }} return n; }}\n",
        generator_prelude()
    )
}

#[test]
fn a_declared_integer_place_updated_through_a_bitwise_operator_keeps_its_type() {
    for (label, body) in DECLARED_INTEGER_PLACE_OPERATORS {
        let source = declared_integer_place_source(body);
        let expected = node_prints(label, &source);
        let out = compile(&source);
        assert!(
            !out.has_errors(),
            "{label}: a bitwise or shift update of a declared integer place cannot retain a \
             fraction, so it must be accepted; got {:?}",
            out.diagnostics
        );
        let rust = out
            .rust_source
            .expect("an accepted source must emit a crate");
        let flat = compact(&rust);
        assert!(
            flat.contains("letmutn:i64=0"),
            "{label}: the declared place must keep its integer type; got:\n{rust}"
        );
        assert!(
            !flat.contains("letmutn:f64"),
            "{label}: the declared place must not be widened to `f64`; got:\n{rust}"
        );
        check_generated_crate(label, &rust);
        let stdout = run_generated_crate(label, &rust, &sync_main(label));
        assert_eq!(
            stdout.trim(),
            expected,
            "{label}: the generated crate must print what node prints for `{body}`; rust:\n{rust}"
        );
    }
}

#[test]
fn an_inferred_integer_place_updated_through_a_bitwise_operator_keeps_its_type() {
    for (label, body) in INFERRED_INTEGER_PLACE_OPERATORS {
        let source = inferred_integer_place_source(body);
        let expected = node_prints(label, &source);
        let out = compile(&source);
        assert!(
            !out.has_errors(),
            "{label}: an inferred integer place updated through `{body}` cannot retain a \
             fraction, so it must be accepted; got {:?}",
            out.diagnostics
        );
        let rust = out
            .rust_source
            .expect("an accepted source must emit a crate");
        let flat = compact(&rust);
        assert!(
            flat.contains("letmutn:i64=0"),
            "{label}: the inferred place must stay an integer; got:\n{rust}"
        );
        check_generated_crate(label, &rust);
        let stdout = run_generated_crate(label, &rust, &sync_main(label));
        assert_eq!(
            stdout.trim(),
            expected,
            "{label}: the generated crate must print what node prints for `{body}`; rust:\n{rust}"
        );
    }
}

#[test]
fn an_arithmetic_update_of_a_declared_integer_place_is_still_refused() {
    for (label, body, expected) in [
        ("add_compound", "n += v;", "1.5"),
        ("add_plain", "n = n + v;", "1.5"),
        ("mul_compound", "n *= v;", "0"),
        ("assign_plain", "n = v;", "1.5"),
    ] {
        let source = arithmetic_update_source(body);
        let node = node_prints(label, &source);
        assert_eq!(
            node, expected,
            "{label}: the node oracle must produce the documented value for `{body}`"
        );
        assert_refused(label, &source, "E0518");
    }
}

const FREE_INTEGER_PARAMETER: &str = "
function* gen(x: number): Generator<number> { yield x; }
function f(a: i64): number { return a; }
function helper(): number { let n: i64 = 0; for (const v of gen(1.5)) { n = n + v; } return f(n); }
export function got(): number { return helper(); }
";

const NUMBER_METHOD_DECLARED_FIRST: &str = "
function* gen(x: number): Generator<number> { yield x; }
class A { f(a: i64): number { return a; } }
class B { f(a: number): number { return a; } }
function helper(): number { let n: i64 = 0; for (const v of gen(1.5)) { n = n + v; } return new B().f(n); }
export function got(): number { return helper(); }
";

const NUMBER_METHOD_DECLARED_LAST: &str = "
function* gen(x: number): Generator<number> { yield x; }
class B { f(a: number): number { return a; } }
class A { f(a: i64): number { return a; } }
function helper(): number { let n: i64 = 0; for (const v of gen(1.5)) { n = n + v; } return new B().f(n); }
export function got(): number { return helper(); }
";

const INTEGER_METHOD_DECLARED_FIRST: &str = "
function* gen(x: number): Generator<number> { yield x; }
class A { f(a: i64): number { return a; } }
class B { f(a: number): number { return a; } }
function helper(): number { let n: i64 = 0; for (const v of gen(1.5)) { n = n + v; } return new A().f(n); }
export function got(): number { return helper(); }
";

const INTEGER_METHOD_DECLARED_LAST: &str = "
function* gen(x: number): Generator<number> { yield x; }
class B { f(a: number): number { return a; } }
class A { f(a: i64): number { return a; } }
function helper(): number { let n: i64 = 0; for (const v of gen(1.5)) { n = n + v; } return new A().f(n); }
export function got(): number { return helper(); }
";

const FREE_INTEGER_FUNCTION_BESIDE_A_NUMBER_METHOD: &str = "
function* gen(x: number): Generator<number> { yield x; }
function f(a: i64): number { return a; }
class B { f(a: number): number { return a; } }
function helper(): number { let n: i64 = 0; for (const v of gen(1.5)) { n = n + v; } return new B().f(n); }
export function got(): number { return helper(); }
";

const FREE_INTEGER_FUNCTION_BESIDE_A_METHOD: &str = "
function* gen(x: number): Generator<number> { yield x; }
function f(a: i64): number { return a; }
class B { f(a: number): number { return a; } }
function helper(): number { let n: i64 = 0; for (const v of gen(1.5)) { n = n + v; } return f(n); }
export function got(): number { return helper(); }
";

const INHERITED_INTEGER_METHOD: &str = "
function* gen(x: number): Generator<number> { yield x; }
class Base { f(a: i64): number { return a; } }
class Derived extends Base { }
function helper(): number { let n: i64 = 0; for (const v of gen(1.5)) { n = n + v; } return new Derived().f(n); }
export function got(): number { return helper(); }
";

const INHERITED_NUMBER_METHOD: &str = "
function* gen(x: number): Generator<number> { yield x; }
class Base { f(a: number): number { return a; } }
class Derived extends Base { }
function helper(): number { let n: i64 = 0; for (const v of gen(1.5)) { n = n + v; } return new Derived().f(n); }
export function got(): number { return helper(); }
";

const STATIC_INTEGER_METHOD: &str = "
function* gen(x: number): Generator<number> { yield x; }
class B { static f(a: i64): number { return a; } }
function helper(): number { let n: i64 = 0; for (const v of gen(1.5)) { n = n + v; } return B.f(n); }
export function got(): number { return helper(); }
";

const VARIABLE_RECEIVER_INTEGER_METHOD: &str = "
function* gen(x: number): Generator<number> { yield x; }
class B { f(a: i64): number { return a; } }
function helper(): number { let n: i64 = 0; for (const v of gen(1.5)) { n = n + v; } const b = new B(); return b.f(n); }
export function got(): number { return helper(); }
";

const CALL_THROUGH_A_FUNCTION_VALUE: &str = "
function* gen(x: number): Generator<number> { yield x; }
function helper(): number { let n: i64 = 0; for (const v of gen(1.5)) { n = n + v; } const g = (a: i64): number => a; return g(n); }
export function got(): number { return helper(); }
";

const HOISTED_INTEGER_FUNCTION: &str = "
function* gen(x: number): Generator<number> { yield x; }
function helper(): number { let n: i64 = 0; for (const v of gen(1.5)) { n = n + v; } return f(n); }
function f(a: i64): number { return a; }
export function got(): number { return helper(); }
";

const GENERIC_IDENTITY_CALLEE: &str = "
function* gen(x: number): Generator<number> { yield x; }
function f<T>(a: T): T { return a; }
function helper(): number { let n: i64 = 0; for (const v of gen(1.5)) { n = n + v; } return f(n); }
export function got(): number { return helper(); }
";

const GENERIC_CALLEE_WITH_A_CONCRETE_INTEGER_PARAMETER: &str = "
function* gen(x: number): Generator<number> { yield x; }
function f<T>(a: i64, b: T): number { return a; }
function helper(): number { let n: i64 = 0; for (const v of gen(1.5)) { n = n + v; } return f(n, n); }
export function got(): number { return helper(); }
";

#[test]
fn a_widened_integer_place_passed_to_a_free_integer_parameter_is_refused() {
    assert_eq!(
        node_prints("rd79_free_integer_parameter_node", FREE_INTEGER_PARAMETER),
        "1.5",
        "node keeps the fractional accumulator across the call, so the call boundary must not \
         silently truncate it"
    );
    assert_refused(
        "rd79_free_integer_parameter",
        FREE_INTEGER_PARAMETER,
        "E0518",
    );
}

#[test]
fn a_widened_integer_place_passed_to_a_number_method_is_accepted_in_both_declaration_orders() {
    for (label, source) in [
        ("rd79_number_method_first", NUMBER_METHOD_DECLARED_FIRST),
        ("rd79_number_method_last", NUMBER_METHOD_DECLARED_LAST),
    ] {
        let rust = assert_matches_node(label, source, "1.5");
        let flat = compact(&rust);
        assert!(
            flat.contains("implB"),
            "{label}: the call must resolve to `B.f`, whose parameter is `number`; got:\n{rust}"
        );
        assert!(
            !flat.contains("asi64"),
            "{label}: the number parameter must receive the widened place unchanged; got:\n{rust}"
        );
    }
}

#[test]
fn a_widened_integer_place_passed_to_an_integer_method_is_refused_in_both_declaration_orders() {
    for (label, source) in [
        ("rd79_integer_method_first", INTEGER_METHOD_DECLARED_FIRST),
        ("rd79_integer_method_last", INTEGER_METHOD_DECLARED_LAST),
    ] {
        assert_eq!(
            node_prints(label, source),
            "1.5",
            "{label}: node keeps the fractional accumulator, so the integer parameter would \
             truncate it"
        );
        assert_refused(label, source, "E0518");
    }
}

#[test]
fn a_free_integer_function_and_a_same_named_method_do_not_interfere() {
    let rust = assert_matches_node(
        "rd79_free_beside_number_method",
        FREE_INTEGER_FUNCTION_BESIDE_A_NUMBER_METHOD,
        "1.5",
    );
    let flat = compact(&rust);
    assert!(
        flat.contains("fnf<"),
        "the free function must still be emitted; got:\n{rust}"
    );
    assert!(
        flat.contains("implB"),
        "the method must still be emitted on its own class; got:\n{rust}"
    );
    assert_eq!(
        node_prints(
            "rd79_free_used_directly_node",
            FREE_INTEGER_FUNCTION_BESIDE_A_METHOD
        ),
        "1.5",
        "node keeps the fractional accumulator through the free function too"
    );
    assert_refused(
        "rd79_free_used_directly",
        FREE_INTEGER_FUNCTION_BESIDE_A_METHOD,
        "E0518",
    );
}

#[test]
fn an_inherited_method_boundary_follows_the_receiver_class() {
    let rust = assert_matches_node(
        "rd79_inherited_number_method",
        INHERITED_NUMBER_METHOD,
        "1.5",
    );
    assert!(
        !compact(&rust).contains("asi64"),
        "the inherited number parameter must receive the widened place unchanged; got:\n{rust}"
    );
    assert_eq!(
        node_prints(
            "rd79_inherited_integer_method_node",
            INHERITED_INTEGER_METHOD
        ),
        "1.5",
        "node keeps the fractional accumulator through the inherited integer method"
    );
    assert_refused(
        "rd79_inherited_integer_method",
        INHERITED_INTEGER_METHOD,
        "E0518",
    );
}

#[test]
fn a_static_integer_method_and_a_variable_receiver_integer_method_are_refused() {
    for (label, source) in [
        ("rd79_static_integer_method", STATIC_INTEGER_METHOD),
        (
            "rd79_variable_receiver_integer_method",
            VARIABLE_RECEIVER_INTEGER_METHOD,
        ),
    ] {
        assert_eq!(
            node_prints(label, source),
            "1.5",
            "{label}: node keeps the fractional accumulator across the call"
        );
        assert_refused(label, source, "E0518");
    }
}

#[test]
fn a_generic_identity_callee_keeps_node_s_value() {
    assert_matches_node(
        "rd79_generic_identity_callee",
        GENERIC_IDENTITY_CALLEE,
        "1.5",
    );
}

#[test]
fn a_generic_callee_with_a_concrete_integer_parameter_is_refused() {
    assert_eq!(
        node_prints(
            "rd79_generic_integer_parameter_node",
            GENERIC_CALLEE_WITH_A_CONCRETE_INTEGER_PARAMETER
        ),
        "1.5",
        "node keeps the fractional accumulator through the specialized callee"
    );
    assert_refused(
        "rd79_generic_integer_parameter",
        GENERIC_CALLEE_WITH_A_CONCRETE_INTEGER_PARAMETER,
        "E0518",
    );
}

#[test]
fn a_hoisted_integer_function_declared_after_the_call_is_refused() {
    assert_eq!(
        node_prints(
            "rd79_hoisted_integer_function_node",
            HOISTED_INTEGER_FUNCTION
        ),
        "1.5",
        "node keeps the fractional accumulator across the hoisted call"
    );
    assert_refused(
        "rd79_hoisted_integer_function",
        HOISTED_INTEGER_FUNCTION,
        "E0518",
    );
}

#[test]
fn a_call_through_a_function_value_is_not_refused() {
    let out = compile(CALL_THROUGH_A_FUNCTION_VALUE);
    assert!(
        !out.has_errors(),
        "a call through a function value is not a resolved callee signature, so this pass must \
         leave it alone; got {:?}",
        out.diagnostics
    );
    let rust = out
        .rust_source
        .expect("the accepted function-value call must reach the backend");
    let flat = compact(&rust);
    assert!(
        flat.contains("letmutn:f64=0.0"),
        "the accumulator must still widen to `f64`; got:\n{rust}"
    );
    assert!(
        flat.contains("asi64"),
        "the function-value call still truncates the widened place through `as i64`; got:\n{rust}"
    );
    assert_eq!(
        node_prints("rd79_function_value_node", CALL_THROUGH_A_FUNCTION_VALUE),
        "1.5",
        "node keeps the fractional accumulator through the function value"
    );
    check_generated_crate("rd79_function_value", &rust);
    let output = run_generated_crate_output(
        "rd79_function_value",
        &rust,
        &sync_main("rd79_function_value"),
    );
    assert!(
        output.status.success(),
        "the accepted function-value call must still build and run;\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        "1",
        "the accepted source prints the truncated `1` where node prints `1.5`; this residual \
         divergence is pinned here because the callee is a function value, not a resolved \
         signature"
    );
}

const WIDENED_PLACE_IN_A_COMPUTED_ARRAY_INDEX: &str = "
function* gen(x: number): Generator<number> { yield x; }
export function got(): number { let n: i64 = 0; const a = [10, 20, 30]; for (const v of gen(1.5)) { n = n + v; } return a[n + 1]; }
";

#[test]
fn a_widened_place_inside_a_computed_array_index_is_refused() {
    let source = WIDENED_PLACE_IN_A_COMPUTED_ARRAY_INDEX;
    assert_eq!(
        node_prints("rd79_computed_index_node", source),
        "undefined",
        "node reads an absent slot for the fractional index `n + 1`, while the backend truncates \
         it through `as i64` and reads `a[2]`"
    );
    assert_refused("rd79_computed_index", source, "E0518");
}

const NULLISH_FALLBACK_SHAPES: &[(&str, &str, &str)] = &[
    (
        "rd79_coalesce_number_fallback",
        "function id<T>(v: T): T { return v; }\nexport function got(): number { const z: number | null = 7; return id(z ?? 0); }\n",
        "7",
    ),
    (
        "rd79_coalesce_null_fallback",
        "function id<T>(v: T): T { return v; }\nexport function got(): number { const x: number | null = null; const r = id(x ?? null); if (r === null) { return -1; } return 1; }\n",
        "-1",
    ),
    (
        "rd79_coalesce_undefined_fallback",
        "function id<T>(v: T): T { return v; }\nexport function got(): number { const x: number | null = null; const r = id(x ?? undefined); if (r === undefined) { return -2; } return 1; }\n",
        "-2",
    ),
    (
        "rd79_coalesce_void_fallback",
        "function id<T>(v: T): T { return v; }\nexport function got(): number { const z: number | null = 7; const r = id(z ?? void 0); if (r === undefined) { return -4; } return 7; }\n",
        "7",
    ),
    (
        "rd79_coalesce_optional_fallback",
        "function id<T>(v: T): T { return v; }\nexport function got(): number { const x: number | null = null; let y: number | undefined = undefined; const r = id(x ?? y); if (r === undefined) { return -3; } return 1; }\n",
        "-3",
    ),
    (
        "rd79_coalesce_triple_nested",
        "function id<T>(v: T): T { return v; }\nexport function got(): number { const x: number | null = null; return id(x ?? (x ?? (x ?? 3))); }\n",
        "3",
    ),
    (
        "rd79_coalesce_plain_outside_a_generic_call",
        "export function got(): number { const x: number | null = null; return x ?? 0; }\n",
        "0",
    ),
    (
        "rd79_coalesce_literal_lhs",
        "function id<T>(v: T): T { return v; }\nexport function got(): number { return id(1.5 ?? 0); }\n",
        "1.5",
    ),
];

#[test]
fn the_nullish_fallback_shapes_still_resolve_to_the_same_values() {
    for &(label, source, expected) in NULLISH_FALLBACK_SHAPES {
        assert_matches_node(label, source, expected);
    }
}

fn deep_nullish_fallback_source(depth: usize) -> String {
    let mut expression = String::from("0");
    for _ in 0..depth {
        expression = format!("x ?? ({expression})");
    }
    format!(
        "function id<T>(v: T): T {{ return v; }}\nexport function got(): number {{ let x: \
         number | null = null; return id({expression}); }}\n"
    )
}

#[test]
fn a_deeply_nested_nullish_fallback_is_resolved_in_one_scan() {
    const DEPTH: usize = 26;
    let source = deep_nullish_fallback_source(DEPTH);
    let node = node_prints("rd79_deep_nullish", &source);
    assert_eq!(
        node, "0",
        "node reduces a nullish chain over `null` to the innermost fallback"
    );
    let started = Instant::now();
    let out = compile(&source);
    let elapsed = started.elapsed();
    assert!(
        !out.has_errors(),
        "the nested nullish chain must compile; got {:?}",
        out.diagnostics
    );
    assert!(
        elapsed < Duration::from_secs(10),
        "resolving `{DEPTH}` nested nullish fallbacks took {elapsed:?}; the right-nested coalesce \
         must share one static hint between the nullish-kind check and the operand join instead of \
         scanning the right-hand subtree twice per level"
    );
    let rust = out
        .rust_source
        .expect("the nested nullish chain must reach the backend");
    check_generated_crate("rd79_deep_nullish", &rust);
    let stdout = run_generated_crate("rd79_deep_nullish", &rust, &sync_main("rd79_deep_nullish"));
    assert_eq!(
        stdout.trim(),
        node,
        "the generated crate must print what node prints; rust:\n{rust}"
    );
}
