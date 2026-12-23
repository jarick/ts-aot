use std::sync::atomic::{AtomicU64, Ordering};

use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};
use ts_aot_test_support::{check_generated_crate, run_generated_crate};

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
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_rd75_node_{}_{}_{}",
        std::process::id(),
        label,
        counter
    ));
    std::fs::create_dir_all(&dir).expect("create the node fixture directory");
    let _directory = NodeFixtureDirectory(dir.clone());
    let file = dir.join("fixture.ts");
    let suffix = if source.contains("Promise<number> {") {
        "Promise.resolve(got()).then((v) => console.log(String(v)));"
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

const WIDENED_PLACE_RETURNED: &str = "
function* gen(x: number): Generator<number> { yield x; }
function helper(): i64 { let n: i64 = 0; for (const v of gen(1.5)) { n = n + v; } return n; }
export function got(): number { return helper(); }
";

const WIDENED_PLACE_PASSED_TO_AN_INTEGER_PARAMETER: &str = "
function* gen(x: number): Generator<number> { yield x; }
function f(a: i64): number { return a; }
function helper(): number { let n: i64 = 0; for (const v of gen(1.5)) { n = n + v; } return f(n); }
export function got(): number { return helper(); }
";

const WIDENED_PLACE_PASSED_TO_A_NUMBER_PARAMETER: &str = "
function* gen(x: number): Generator<number> { yield x; }
function f(a: number): number { return a; }
function helper(): number { let n: i64 = 0; for (const v of gen(1.5)) { n = n + v; } return f(n); }
export function got(): number { return helper(); }
";

const WIDENED_PLACE_USED_AS_AN_ARRAY_INDEX: &str = "
function* gen(x: number): Generator<number> { yield x; }
export function got(): number { let n: i64 = 0; const a = [10, 20, 30]; for (const v of gen(1.5)) { n = n + v; } return a[n]; }
";

const WIDENED_PLACE_RETURNED_AS_A_NUMBER: &str = "
function* gen(x: number): Generator<number> { yield x; }
export function got(): number { let n: i64 = 0; for (const v of gen(1.5)) { n = n + v; } return n; }
";

const GENERATOR_INTO_AN_INFERRED_LOCAL: &str = "
function* gen(): Generator<number> { yield 1.5; }
export function got(): number { let x = 0; x = gen(); return x.next().value ?? 0; }
";

const GENERATOR_INTO_AN_INFERRED_LOCAL_FROM_A_GENERIC: &str = "
function* gen<T>(x: T): Generator<T> { yield x; }
export function got(): number { let x = 0; x = gen(1.5); return x.next().value ?? 0; }
";

const GENERATOR_INTO_A_TRY_BODY_LOCAL: &str = "
function* gen(): Generator<number> { yield 1.5; }
export function got(): number { let x = 0; try { x = gen(); } catch (e) { x = 0; } return 0; }
";

const GENERATOR_INTO_A_CATCH_LOCAL: &str = "
function* gen(): Generator<number> { yield 1.5; }
export function got(): number { let x = 0; try { x = 0; } catch (e) { x = gen(); } return 0; }
";

const GENERATOR_INTO_A_FINALLY_LOCAL: &str = "
function* gen(): Generator<number> { yield 1.5; }
export function got(): number { let x = 0; try { x = 0; } finally { x = gen(); } return 0; }
";

const GENERATOR_INTO_A_GLOBAL: &str = "
function* gen(): Generator<number> { yield 1.5; }
let g = 0;
export function got(): number { g = gen(); return 0; }
";

const GENERATOR_INTO_A_FIELD: &str = "
function* gen(): Generator<number> { yield 1.5; }
class C { f: number = 0; }
export function got(): number { const c = new C(); c.f = gen(); return 0; }
";

const GENERATOR_INTO_AN_INFERRED_DECLARATION: &str = "
function* gen(): Generator<number> { yield 1.5; }
export function got(): number { let x = gen(); return x.next().value ?? 0; }
";

const METHOD_GENERATOR_COALESCE: &str = "
class Box { *gen(): Generator<number> { yield 1.5; } }
function* gen2<T>(x: T): Generator<T> { yield x; }
export function got(): number { let acc: f64 = 0; for (const v of gen2(new Box().gen().next().value ?? 2)) { acc = acc + (v as number); } return acc; }
";

#[test]
fn a_widened_integer_place_returned_from_an_integer_function_is_refused() {
    let node = node_prints("rd75_widened_return_node", WIDENED_PLACE_RETURNED);
    assert_eq!(
        node, "1.5",
        "node keeps the fractional accumulator, so emitting `(n) as i64` silently diverges"
    );
    let out = assert_refused("rd75_widened_return", WIDENED_PLACE_RETURNED, "E0518");
    let diagnostic = out
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code.as_str() == "E0518")
        .expect("assert_refused already proved the code");
    assert!(
        diagnostic.message.contains("f64") && diagnostic.message.contains("truncate"),
        "the refusal must explain the widening and the truncation; got {:?}",
        diagnostic.message
    );
}

#[test]
fn a_widened_integer_place_passed_to_an_integer_parameter_is_refused() {
    let node = node_prints(
        "rd75_widened_parameter_node",
        WIDENED_PLACE_PASSED_TO_AN_INTEGER_PARAMETER,
    );
    assert_eq!(
        node, "1.5",
        "node keeps the fractional accumulator across the call, so the call boundary must not \
         silently truncate it"
    );
    let out = assert_refused(
        "rd75_widened_parameter",
        WIDENED_PLACE_PASSED_TO_AN_INTEGER_PARAMETER,
        "E0518",
    );
    let diagnostic = out
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code.as_str() == "E0518")
        .expect("assert_refused already proved the code");
    assert!(
        diagnostic.message.contains("f64") && diagnostic.message.contains("truncate"),
        "the refusal must explain the widening and the truncation; got {:?}",
        diagnostic.message
    );
    let rust = assert_matches_node(
        "rd75_widened_parameter_number",
        WIDENED_PLACE_PASSED_TO_A_NUMBER_PARAMETER,
        "1.5",
    );
    assert!(
        compact(&rust).contains("letmutn:f64=0.0"),
        "the widened accumulator must stay `f64` when the call boundary is a `number` parameter; \
         got:\n{rust}"
    );
}

#[test]
fn a_widened_integer_place_used_as_an_array_index_is_refused() {
    let node = node_prints(
        "rd75_widened_index_node",
        WIDENED_PLACE_USED_AS_AN_ARRAY_INDEX,
    );
    assert_eq!(
        node, "undefined",
        "node reads an absent array slot for a fractional index; the runtime panics instead"
    );
    assert_refused(
        "rd75_widened_index",
        WIDENED_PLACE_USED_AS_AN_ARRAY_INDEX,
        "E0518",
    );
}

#[test]
fn a_widened_integer_place_returned_as_a_number_keeps_node_s_value() {
    let rust = assert_matches_node(
        "rd75_widened_return_number",
        WIDENED_PLACE_RETURNED_AS_A_NUMBER,
        "1.5",
    );
    assert!(
        compact(&rust).contains("letmutn:f64=0.0"),
        "the declared accumulator must still widen to f64 when the boundary is a number; \
         got:\n{rust}"
    );
}

#[test]
fn a_generator_assigned_into_a_scalar_place_is_refused_everywhere() {
    for (label, source) in [
        ("rd75_refused_inferred", GENERATOR_INTO_AN_INFERRED_LOCAL),
        (
            "rd75_refused_inferred_generic",
            GENERATOR_INTO_AN_INFERRED_LOCAL_FROM_A_GENERIC,
        ),
        ("rd75_refused_try_body", GENERATOR_INTO_A_TRY_BODY_LOCAL),
        ("rd75_refused_catch", GENERATOR_INTO_A_CATCH_LOCAL),
        ("rd75_refused_finally", GENERATOR_INTO_A_FINALLY_LOCAL),
        ("rd75_refused_global", GENERATOR_INTO_A_GLOBAL),
        ("rd75_refused_field", GENERATOR_INTO_A_FIELD),
    ] {
        assert_refused(label, source, "E0517");
    }
}

#[test]
fn a_generator_initializing_an_inferred_local_matches_node() {
    let rust = assert_matches_node(
        "rd75_generator_inferred_declaration",
        GENERATOR_INTO_AN_INFERRED_DECLARATION,
        "1.5",
    );
    assert!(
        compact(&rust).contains("Generator<f64>"),
        "the inferred local must take the generator type from its initializer; got:\n{rust}"
    );
}

#[test]
fn a_method_generator_coalesce_hint_specializes_at_the_float_element() {
    let rust = assert_matches_node(
        "rd75_method_generator_coalesce",
        METHOD_GENERATOR_COALESCE,
        "1.5",
    );
    let flat = compact(&rust);
    assert!(
        !flat.contains("asi64"),
        "the coalesce result must not reach the generator through `as i64`; got:\n{rust}"
    );
    assert!(
        !flat.contains("Generator<i64>"),
        "the outer generator must be specialized at `f64`, not `i64`; got:\n{rust}"
    );
}
