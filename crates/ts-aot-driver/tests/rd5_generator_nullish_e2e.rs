use std::sync::atomic::{AtomicU64, Ordering};

use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};
use ts_aot_test_support::run_generated_crate;

static NODE_FIXTURE_COUNTER: AtomicU64 = AtomicU64::new(0);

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
            emit: EmitStage::Rust,
            module: true,
        },
    )
}

fn node_script_output(label: &str, source: &str, tail: &str) -> String {
    let counter = NODE_FIXTURE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_rd5_gen_{}_{}_{}_{}",
        std::process::id(),
        label,
        counter,
        nanos
    ));
    std::fs::create_dir(&dir).expect("create the node fixture directory exclusively");
    let _directory = NodeFixtureDirectory(dir.clone());
    let file = dir.join("fixture.ts");
    std::fs::write(&file, format!("{source}\n{tail}\n")).expect("write the node fixture");
    let output = std::process::Command::new("node")
        .arg("--experimental-strip-types")
        .arg(&file)
        .output()
        .expect("run node --experimental-strip-types");
    assert!(
        output.status.success(),
        "node --experimental-strip-types must run the fixture;\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn node_number(label: &str, source: &str, expression: &str) -> f64 {
    let printed = node_script_output(label, source, &format!("console.log({expression});"));
    printed.parse::<f64>().unwrap_or_else(|_| {
        panic!(
            "node --experimental-strip-types must print a number for `{expression}`; got:\n{printed}"
        )
    })
}

fn assert_generated_number_matches_node(
    label: &str,
    package: &str,
    source: &str,
    call: &str,
) -> f64 {
    let expected = node_number(label, source, call);
    let out = compile(source);
    assert!(
        !out.has_errors(),
        "the source must compile; got {:?}",
        out.diagnostics
    );
    let rust = out.rust_source.expect("rust_source");
    let main = format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\n\
         struct NoHost;\nimpl Host for NoHost {{}}\n\n\
         fn main() {{\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    \
         assert_eq!({package}::got(&ctx) as f64, {expected:?}_f64, \"the generated crate \
         must produce the value node --experimental-strip-types produces\");\n    println!(\"ok\");\n}}\n"
    );
    let stdout = run_generated_crate(package, &rust, &main);
    assert!(stdout.contains("ok"), "got stdout:\n{stdout}");
    expected
}

fn assert_refusal(source: &str, code: &str, message: &str) {
    let out = compile(source);
    let diagnostic = out
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code.as_str() == code)
        .unwrap_or_else(|| panic!("expected a {code} diagnostic; got {:?}", out.diagnostics));
    assert!(
        diagnostic.message.contains(message),
        "the {code} must say {message:?}; got: {}",
        diagnostic.message
    );
    assert!(
        out.rust_source.is_none(),
        "a refused source must not emit rust; got:\n{}",
        out.rust_source.unwrap_or_default()
    );
}

fn normalized(rust: &str) -> String {
    rust.chars().filter(|c| !c.is_whitespace()).collect()
}

const YIELD_UNDEFINED_INTO_NULL_ONLY: &str = r"
function* g(): Generator<number | null> { yield undefined; }
export function got(): number {
  for (const v of g()) { return v === undefined ? 1 : 2; }
  return 0;
}
";

const YIELD_NULL_INTO_UNDEFINED_ONLY: &str = r"
function* g(): Generator<number | undefined> { yield null; }
export function got(): number {
  for (const v of g()) { return v === null ? 1 : 2; }
  return 0;
}
";

const BARE_YIELD_INTO_NULL_ONLY: &str = r"
function* g(): Generator<number | null> { yield; }
export function got(): number {
  for (const v of g()) { return 1; }
  return 0;
}
";

const YIELD_UNDEFINED_INTO_NON_OPTIONAL: &str = r"
function* g(): Generator<number> { yield undefined; }
export function got(): number {
  for (const v of g()) { return 1; }
  return 0;
}
";

const BARE_YIELD_INTO_NON_OPTIONAL: &str = r"
function* g(): Generator<number> { yield; }
export function got(): number {
  for (const v of g()) { return 1; }
  return 0;
}
";

const ASYNC_YIELD_UNDEFINED_INTO_NULL_ONLY: &str = r"
async function* g(): AsyncGenerator<number | null> { yield undefined; }
export function got(): number { return 0; }
";

const YIELD_NULL_INTO_NULL_ONLY: &str = r"
function* g(): Generator<number | null> { yield null; }
export function got(): number {
  for (const v of g()) { return v === undefined ? 1 : 2; }
  return 0;
}
";

const YIELD_UNDEFINED_INTO_UNDEFINED_ONLY: &str = r"
function* g(): Generator<number | undefined> { yield undefined; }
export function got(): number {
  for (const v of g()) { return v === undefined ? 1 : 2; }
  return 0;
}
";

const BARE_YIELD_INTO_UNDEFINED_ONLY: &str = r"
function* g(): Generator<number | undefined> { yield; }
export function got(): number {
  for (const v of g()) { return v === undefined ? 1 : 2; }
  return 0;
}
";

const YIELD_NUMBER_INTO_PLAIN: &str = r"
function* g(): Generator<number> { yield 1; yield 2; }
export function got(): number {
  let n = 0;
  for (const v of g()) { n = n + v; }
  return n;
}
";

const GENERATOR_FOR_OF_NARROWING: &str = r"
function* g(): Generator<number | undefined> { yield 1; }
export function got(): number {
  let n = 0;
  for (const v of g()) { if (v === undefined) { continue; } n = n + v; }
  return n;
}
";

const ARRAY_CALL_FOR_OF_NARROWING: &str = r"
function mk(): (number | undefined)[] { return [1, undefined]; }
export function got(): number {
  let n = 0;
  for (const v of mk()) { if (v === undefined) { continue; } n = n + v; }
  return n;
}
";

const GENERATOR_FOR_OF_WITHOUT_NARROWING: &str = r"
function* g(): Generator<number | undefined> { yield 1; }
export function got(): number {
  let n = 0;
  for (const v of g()) { n = n + v; }
  return n;
}
";

#[test]
fn a_yield_of_the_wrong_nullish_kind_is_refused() {
    assert_refusal(
        YIELD_UNDEFINED_INTO_NULL_ONLY,
        "P0019",
        "a `undefined` value is written into a type that only allows `null`",
    );
    assert_refusal(
        YIELD_NULL_INTO_UNDEFINED_ONLY,
        "P0019",
        "a `null` value is written into a type that only allows `undefined`",
    );
    assert_refusal(
        BARE_YIELD_INTO_NULL_ONLY,
        "P0019",
        "a `undefined` value is written into a type that only allows `null`",
    );
    assert_refusal(
        ASYNC_YIELD_UNDEFINED_INTO_NULL_ONLY,
        "P0019",
        "a `undefined` value is written into a type that only allows `null`",
    );
}

#[test]
fn a_yield_of_a_nullish_value_into_a_non_optional_item_is_refused() {
    assert_refusal(
        YIELD_UNDEFINED_INTO_NON_OPTIONAL,
        "P0018",
        "a `undefined` value is used where a non-optional value is required",
    );
    assert_refusal(
        BARE_YIELD_INTO_NON_OPTIONAL,
        "P0018",
        "a `undefined` value is used where a non-optional value is required",
    );
}

#[test]
fn a_yield_of_the_declared_nullish_kind_still_matches_node() {
    assert_eq!(
        assert_generated_number_matches_node(
            "yield_null_into_null_only",
            "rd5_yield_null_into_null_only",
            YIELD_NULL_INTO_NULL_ONLY,
            "got()",
        ),
        2.0,
        "node sees a present `null`, so `v === undefined` is false"
    );
    assert_eq!(
        assert_generated_number_matches_node(
            "yield_undefined_into_undefined_only",
            "rd5_yield_undefined_into_undefined_only",
            YIELD_UNDEFINED_INTO_UNDEFINED_ONLY,
            "got()",
        ),
        1.0,
        "node sees `undefined`, so `v === undefined` holds"
    );
    assert_eq!(
        assert_generated_number_matches_node(
            "bare_yield_into_undefined_only",
            "rd5_bare_yield_into_undefined_only",
            BARE_YIELD_INTO_UNDEFINED_ONLY,
            "got()",
        ),
        1.0,
        "a bare `yield;` yields `undefined`"
    );
    assert_eq!(
        assert_generated_number_matches_node(
            "yield_number_into_plain",
            "rd5_yield_number_into_plain",
            YIELD_NUMBER_INTO_PLAIN,
            "got()",
        ),
        3.0
    );
}

#[test]
fn a_generator_for_of_binding_is_narrowed_like_an_array_element() {
    assert_eq!(
        assert_generated_number_matches_node(
            "generator_for_of_narrowing",
            "rd5_generator_for_of_narrowing",
            GENERATOR_FOR_OF_NARROWING,
            "got()",
        ),
        1.0
    );
    let rust = compile(GENERATOR_FOR_OF_NARROWING)
        .rust_source
        .expect("rust_source");
    let norm = normalized(&rust);
    assert!(
        norm.contains("_narrowed_0"),
        "a generator `for...of` binding must narrow `v` after the `undefined` guard; got:\n{rust}"
    );
    assert!(
        norm.contains("is_none()"),
        "the guard must stay a presence test on the optional item; got:\n{rust}"
    );
    assert_eq!(
        assert_generated_number_matches_node(
            "array_call_for_of_narrowing",
            "rd5_array_call_for_of_narrowing",
            ARRAY_CALL_FOR_OF_NARROWING,
            "got()",
        ),
        1.0
    );
}

#[test]
fn a_generator_for_of_arithmetic_without_a_null_check_stays_refused() {
    assert_refusal(
        GENERATOR_FOR_OF_WITHOUT_NARROWING,
        "P0018",
        "cannot combine an optional value",
    );
}
