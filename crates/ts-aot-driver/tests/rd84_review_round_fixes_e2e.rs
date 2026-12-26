use std::sync::atomic::{AtomicU64, Ordering};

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

fn node_prints(label: &str, source: &str) -> String {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_rd84_node_{}_{}_{}",
        std::process::id(),
        label,
        counter
    ));
    std::fs::create_dir_all(&dir).expect("create the node fixture directory");
    let _directory = NodeFixtureDirectory(dir.clone());
    let file = dir.join("fixture.ts");
    let suffix = if source.contains("async function got") {
        "got().then((v) => console.log(String(v)));"
    } else {
        "console.log(String(got()));"
    };
    std::fs::write(&file, format!("{source}\n{suffix}\n")).expect("write the node fixture");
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

fn compact(rust: &str) -> String {
    rust.chars().filter(|c| !c.is_whitespace()).collect()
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
fn assert_refused(label: &str, source: &str, code: &str) {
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
}

fn generated_stdout(label: &str, source: &str) -> String {
    let rust = emitted(source);
    check_generated_crate(label, &rust);
    let output = run_generated_crate_output(label, &rust, &sync_main(label));
    assert!(
        output.status.success(),
        "{label}: the accepted source must build and run;\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

const ASSIGNED_INTEGRAL_NUMBER_LOCAL_ARGUMENT: &str = "
function* gen(x: number): Generator<number> { yield x; }
function f(a: i64): number { return a; }
export function got(): number { let n: i64 = 0; for (const v of gen(1.5)) { n = n + v; } let y: number = 2; let z = 0; z = y; return f(z); }
";

const COMPOUND_ASSIGNED_INTEGRAL_NUMBER_LOCAL_ARGUMENT: &str = "
function* gen(x: number): Generator<number> { yield x; }
function f(a: i64): number { return a; }
export function got(): number { let n: i64 = 0; for (const v of gen(1.5)) { n = n + v; } let y: number = 2; let z = 0; z += y; return f(z); }
";

const HUGE_DECIMAL_LITERAL_ARGUMENT: &str = "
function* gen(x: number): Generator<number> { yield x; }
function f(a: i64): number { return a; }
export function got(): number { let n: i64 = 0; for (const v of gen(1.5)) { n = n + v; } let x: number = 18446744073709551615; return f(x); }
";

const HUGE_HEX_LITERAL_ARGUMENT: &str = "
function* gen(x: number): Generator<number> { yield x; }
function f(a: i64): number { return a; }
export function got(): number { let n: i64 = 0; for (const v of gen(1.5)) { n = n + v; } let x: number = 0xFFFFFFFFFFFFFFFF; return f(x); }
";

const HUGE_ASSERTED_LITERAL_ARGUMENT: &str = "
function* gen(x: number): Generator<number> { yield x; }
function f(a: i64): number { return a; }
export function got(): number { let n: i64 = 0; for (const v of gen(1.5)) { n = n + v; } let y: number = 18446744073709551615 as number; return f(y); }
";

const IN_RANGE_WIDE_LITERAL_ARGUMENT: &str = "
function* gen(x: number): Generator<number> { yield x; }
function f(a: i64): number { return a; }
export function got(): number { let n: i64 = 0; for (const v of gen(1.5)) { n = n + v; } let x: number = 4611686018427387904; return f(x); }
";

const NUMBER_LITERAL_COALESCE_WITH_NULL_ALIAS: &str = "
type A = null;
export function got(): number { let w = 5 ?? 6; return w; }
";

const NUMBER_LITERAL_COALESCE_WITHOUT_AN_ALIAS: &str = "
export function got(): number { let w = 5 ?? 6; return w; }
";

const NUMBER_LITERAL_COALESCE_WITH_VOID_ALIAS: &str = "
type A = void;
export function got(): number { let w = 5 ?? 6; return w; }
";

const BOOL_LITERAL_COALESCE_WITH_UNDEFINED_ALIAS: &str = "
type A = undefined;
export function got(): number { let w = true ?? false; return w ? 1 : 0; }
";

const STRING_LITERAL_COALESCE_WITH_NULL_ALIAS: &str = "
type A = null;
export function got(): number { let w = \"a\" ?? \"b\"; return w.length; }
";

const FLOAT_LITERAL_COALESCE_WITH_NULL_ALIAS: &str = "
type A = null;
export function got(): number { let w = 2.5 ?? 6; return w; }
";

const GENERATOR_NUMBER_LITERAL_COALESCE_WITH_NULL_ALIAS: &str = "
type A = null;
function* gen(): Generator<number> { let w = 5 ?? 6; yield w; }
export function got(): number { let t = 0; for (const v of gen()) { t = t + v; } return t; }
";

const NEW_WITH_FRACTIONAL_ARGUMENT: &str = "
function* gen(x: number): Generator<number> { yield x; }
class C { a: i64 = 0; constructor(x: i64) { this.a = x; } }
export function got(): number { let n: i64 = 0; for (const v of gen(1.5)) { n = n + v; } const c = new C(2.5); return c.a; }
";

const NEW_WITH_INTEGRAL_ARGUMENT: &str = "
function* gen(x: number): Generator<number> { yield x; }
class C { a: i64 = 0; constructor(x: i64) { this.a = x; } }
export function got(): number { let n: i64 = 0; for (const v of gen(1.5)) { n = n + v; } const c = new C(2); return c.a; }
";

const AWAIT_FRACTIONAL_ARGUMENT: &str = "
function* gen(x: number): Generator<number> { yield x; }
async function acc(): Promise<number> { return 2.5; }
function f(a: i64): number { return a; }
export async function got(): Promise<number> { let n: i64 = 0; for (const v of gen(1.5)) { n = n + v; } return f(await acc()); }
";

const MONOMORPHIZED_FRACTIONAL_ARGUMENT: &str = "
function* gen(x: number): Generator<number> { yield x; }
function id<T>(a: T): T { return a; }
export function got(): number { let n: i64 = 0; for (const v of gen(1.5)) { n = n + v; } return id<i64>(2.5); }
";

#[test]
fn an_assigned_integral_number_local_as_a_call_argument_is_accepted_where_a_widened_place_exists() {
    let rust = assert_matches_node(
        "rd84_assigned_integral_number_local",
        ASSIGNED_INTEGRAL_NUMBER_LOCAL_ARGUMENT,
        "2",
    );
    assert!(
        compact(&rust).contains("letmutz:i64=0"),
        "an assignment whose value is provably integral must not widen the inferred integer local; \
         got:\n{rust}"
    );
}

#[test]
fn a_compound_assigned_integral_number_local_argument_is_accepted_where_a_widened_place_exists() {
    let rust = assert_matches_node(
        "rd84_compound_assigned_integral_number_local",
        COMPOUND_ASSIGNED_INTEGRAL_NUMBER_LOCAL_ARGUMENT,
        "2",
    );
    assert!(
        compact(&rust).contains("letmutz:i64=0"),
        "a compound update whose right operand is provably integral must not widen the inferred \
         integer local; got:\n{rust}"
    );
}

#[test]
fn an_out_of_range_integer_literal_local_argument_is_refused_fail_closed() {
    for (label, source, node) in [
        (
            "rd84_huge_decimal_literal",
            HUGE_DECIMAL_LITERAL_ARGUMENT,
            "18446744073709552000",
        ),
        (
            "rd84_huge_hex_literal",
            HUGE_HEX_LITERAL_ARGUMENT,
            "18446744073709552000",
        ),
        (
            "rd84_huge_asserted_literal",
            HUGE_ASSERTED_LITERAL_ARGUMENT,
            "18446744073709552000",
        ),
    ] {
        assert_eq!(
            node_prints(label, source),
            node,
            "{label}: node rounds the literal through `f64`, so an `i64` parameter cannot carry it"
        );
        assert_refused(label, source, "E0518");
    }
}

#[test]
fn an_in_range_wide_integer_literal_local_argument_keeps_node_s_value() {
    let rust = assert_matches_node(
        "rd84_in_range_wide_literal",
        IN_RANGE_WIDE_LITERAL_ARGUMENT,
        "4611686018427388000",
    );
    assert!(
        compact(&rust).contains("letx:f64=4611686018427387904.0"),
        "the declared `number` local keeps the f64 width and converts exactly through `as i64`; \
         got:\n{rust}"
    );
}

#[test]
fn a_literal_left_operand_of_coalesce_keeps_its_kind_under_an_unrelated_alias() {
    for (label, source, expected, declaration) in [
        (
            "rd84_null_alias_number_literal",
            NUMBER_LITERAL_COALESCE_WITH_NULL_ALIAS,
            "5",
            "letw:i64=5",
        ),
        (
            "rd84_void_alias_number_literal",
            NUMBER_LITERAL_COALESCE_WITH_VOID_ALIAS,
            "5",
            "letw:i64=5",
        ),
        (
            "rd84_undefined_alias_bool_literal",
            BOOL_LITERAL_COALESCE_WITH_UNDEFINED_ALIAS,
            "1",
            "letw:bool=true",
        ),
        (
            "rd84_null_alias_string_literal",
            STRING_LITERAL_COALESCE_WITH_NULL_ALIAS,
            "1",
            "letw:ts_aot_runtime::JsString",
        ),
        (
            "rd84_null_alias_float_literal",
            FLOAT_LITERAL_COALESCE_WITH_NULL_ALIAS,
            "2.5",
            "letw:f64=2.5",
        ),
    ] {
        let rust = assert_matches_node(label, source, expected);
        assert!(
            compact(&rust).contains(declaration),
            "{label}: the coalesce result of a literal left operand must take the literal's type, \
             not the first interned type; got:\n{rust}"
        );
    }
}

#[test]
fn a_literal_left_operand_of_coalesce_without_an_alias_keeps_its_kind() {
    let rust = assert_matches_node(
        "rd84_plain_number_literal",
        NUMBER_LITERAL_COALESCE_WITHOUT_AN_ALIAS,
        "5",
    );
    assert!(
        compact(&rust).contains("letw:i64=5"),
        "in a program without an alias the first interned type is the float type, so the type \
         repair pass must not overwrite the coalesce result with the literal's placeholder type; \
         got:\n{rust}"
    );
}

#[test]
fn a_literal_left_operand_of_coalesce_inside_a_generator_keeps_its_kind() {
    assert_matches_node(
        "rd84_generator_literal_coalesce",
        GENERATOR_NUMBER_LITERAL_COALESCE_WITH_NULL_ALIAS,
        "5",
    );
}

#[test]
fn a_constructor_argument_that_is_a_fractional_literal_is_refused_where_a_widened_place_exists() {
    assert_eq!(
        node_prints("rd84_new_fractional_node", NEW_WITH_FRACTIONAL_ARGUMENT),
        "2.5",
        "node keeps the fractional constructor argument"
    );
    assert_refused("rd84_new_fractional", NEW_WITH_FRACTIONAL_ARGUMENT, "E0518");
}

#[test]
fn a_constructor_argument_that_is_an_integral_literal_keeps_node_s_value() {
    assert_matches_node("rd84_new_integral", NEW_WITH_INTEGRAL_ARGUMENT, "2");
}

#[test]
fn an_awaited_fractional_argument_is_refused_where_a_widened_place_exists() {
    assert_eq!(
        node_prints("rd84_await_fractional_node", AWAIT_FRACTIONAL_ARGUMENT),
        "2.5",
        "node keeps the fractional awaited value"
    );
    assert_refused("rd84_await_fractional", AWAIT_FRACTIONAL_ARGUMENT, "E0518");
}

#[test]
fn a_monomorphized_generic_fractional_argument_documents_the_remaining_divergence() {
    let node = node_prints(
        "rd84_monomorphized_fractional_node",
        MONOMORPHIZED_FRACTIONAL_ARGUMENT,
    );
    assert_eq!(
        node, "2.5",
        "node keeps the fractional argument through the specialized callee"
    );
    let stdout = generated_stdout(
        "rd84_monomorphized_fractional",
        MONOMORPHIZED_FRACTIONAL_ARGUMENT,
    );
    assert_eq!(
        stdout, "2",
        "the specialized callee takes `i64`, so the accepted call truncates 2.5 to 2 where node \
         prints 2.5; the monomorphized callee is no longer a named declaration this pass can \
         resolve, so the truncation is a documented divergence rather than a refusal"
    );
    assert_ne!(
        stdout, node,
        "this explicit divergence test must keep showing the node/crate mismatch"
    );
}
