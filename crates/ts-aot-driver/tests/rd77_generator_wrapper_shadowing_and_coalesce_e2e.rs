use std::fmt::Write as _;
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

fn node_prints(label: &str, source: &str, calls: &[&str]) -> String {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_rd77_node_{}_{}_{}",
        std::process::id(),
        label,
        counter
    ));
    std::fs::create_dir_all(&dir).expect("create the node fixture directory");
    let _directory = NodeFixtureDirectory(dir.clone());
    let file = dir.join("fixture.ts");
    let mut prints = String::new();
    for call in calls {
        writeln!(prints, "console.log(String({call}));").expect("write the node fixture prints");
    }
    std::fs::write(&file, format!("{source}\n{prints}")).expect("write the node fixture");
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

fn sync_main(statements: &str) -> String {
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\nstruct NoHost;\nimpl Host for NoHost {{}}\n\n\
         fn main() {{\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n{statements}\n}}\n"
    )
}

#[track_caller]
fn assert_node_parity(
    label: &str,
    source: &str,
    calls: &[&str],
    expected: &str,
    statements: &str,
) -> String {
    let node = node_prints(label, source, calls);
    assert_eq!(
        node, expected,
        "{label}: the node oracle must produce the fixture's documented values"
    );
    let rust = emitted(source);
    check_generated_crate(label, &rust);
    let stdout = run_generated_crate(label, &rust, &sync_main(statements));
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
        "{label}: a refused source must not emit a crate"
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

const ALIASED_ITERATOR: &str = "
type Iterator<T> = number;
function h(x: Iterator<number>): number { return x; }
export function got(): number { return h(1); }
";

const CLASS_ITERATOR: &str = "
class Iterator {
  v: number;
  constructor(v: number) { this.v = v; }
}
function h(x: Iterator<number>): number { return x.v; }
export function got(): number { return h(new Iterator(5)); }
";

const TYPE_PARAM_ITERATOR: &str = "
function h<Iterator>(x: Iterator<number>): Iterator<number> { return x; }
export function got(): number { return h<number>(7); }
";

const REAL_GENERATOR_PARAMETER: &str = "
function* gen(): Generator<number> { yield 1; }
function h(g: Generator<number>): number { return g.next().value ?? 0; }
export function got(): number { return h(gen()); }
";

const CLOSURE_RETURNS_A_NUMBER: &str = "
function* gen(x: number): Generator<number> { yield x; }
let n: i64 = 0;
export function got(): i64 {
  for (const v of gen(1.5)) { n = n + v; }
  const read = (): number => { return n; };
  read();
  return 0;
}
";

const CLOSURE_RETURNS_AN_INTEGER: &str = "
function* gen(x: number): Generator<number> { yield x; }
let n: i64 = 0;
export function got(): i64 {
  for (const v of gen(1.5)) { n = n + v; }
  const read = (): i64 => { return n; };
  read();
  return 0;
}
";

const INFERRED_CLOSURE_RETURNS_AN_INTEGER: &str = "
function* gen(x: number): Generator<number> { yield x; }
let n: i64 = 0;
export function got(): i64 {
  for (const v of gen(1.5)) { n = n + v; }
  const read = () => { return n; };
  read();
  return 0;
}
";

const NESTED_CLOSURES_RETURN_A_NUMBER: &str = "
function* gen(x: number): Generator<number> { yield x; }
let n: i64 = 0;
export function got(): i64 {
  for (const v of gen(1.5)) { n = n + v; }
  const outer = (): number => {
    const inner = (): number => { return n; };
    return inner() + 0;
  };
  outer();
  return 0;
}
";

const CLOSURE_AS_AN_ARGUMENT_RETURNS_A_NUMBER: &str = "
function run(f: () => number): number { return f(); }
function* gen(x: number): Generator<number> { yield x; }
let n: i64 = 0;
export function got(): i64 {
  for (const v of gen(1.5)) { n = n + v; }
  run((): number => { return n; });
  return 0;
}
";

const NULLABLE_FALLBACK: &str = "
function id<T>(x: T): T { return x; }
export function got(x: number | null): number | null { return id(x ?? null); }
";

const NUMERIC_FALLBACK: &str = "
function id<T>(x: T): T { return x; }
export function got(x: number | null): number { return id(x ?? 0); }
";

const UNDEFINED_FALLBACK: &str = "
function id<T>(x: T): T { return x; }
export function got(x: number | null): number | undefined { return id(x ?? undefined); }
";

const OPTIONAL_FALLBACK: &str = "
function id<T>(x: T): T { return x; }
export function got(x: number | null, y: number | null): number | null { return id(x ?? y); }
";

const NESTED_COALESCE: &str = "
function id<T>(x: T): T { return x; }
export function got(x: number | null): number | null { return id((x ?? null) ?? null); }
";

#[test]
fn an_aliased_iterator_name_is_not_a_generator_wrapper() {
    assert_node_parity(
        "rd77_aliased_iterator",
        ALIASED_ITERATOR,
        &["got()"],
        "1",
        "    println!(\"{}\", rd77_aliased_iterator::got(&ctx));",
    );
}

#[test]
fn a_class_named_iterator_is_not_a_generator_wrapper() {
    assert_node_parity(
        "rd77_class_iterator",
        CLASS_ITERATOR,
        &["got()"],
        "5",
        "    println!(\"{}\", rd77_class_iterator::got(&ctx));",
    );
}

#[test]
fn a_type_parameter_named_iterator_is_not_a_generator_wrapper() {
    assert_node_parity(
        "rd77_type_param_iterator",
        TYPE_PARAM_ITERATOR,
        &["got()"],
        "7",
        "    println!(\"{}\", rd77_type_param_iterator::got(&ctx));",
    );
}

#[test]
fn a_real_generator_parameter_is_still_refused() {
    assert_refused(
        "rd77_real_generator_parameter",
        REAL_GENERATOR_PARAMETER,
        "E0401",
    );
}

#[test]
fn a_closure_return_is_checked_against_its_own_type() {
    assert_node_parity(
        "rd77_closure_number",
        CLOSURE_RETURNS_A_NUMBER,
        &["got()"],
        "0",
        "    println!(\"{}\", rd77_closure_number::got(&ctx));",
    );
}

#[test]
fn an_integer_closure_return_is_still_refused() {
    assert_refused("rd77_closure_integer", CLOSURE_RETURNS_AN_INTEGER, "E0518");
}

#[test]
fn an_inferred_integer_closure_return_is_still_refused() {
    assert_refused(
        "rd77_inferred_closure_integer",
        INFERRED_CLOSURE_RETURNS_AN_INTEGER,
        "E0518",
    );
}

#[test]
fn a_nested_closure_return_is_checked_against_its_own_type() {
    assert_node_parity(
        "rd77_nested_closures",
        NESTED_CLOSURES_RETURN_A_NUMBER,
        &["got()"],
        "0",
        "    println!(\"{}\", rd77_nested_closures::got(&ctx));",
    );
}

#[test]
fn a_closure_argument_return_is_checked_against_its_own_type() {
    assert_node_parity(
        "rd77_closure_argument",
        CLOSURE_AS_AN_ARGUMENT_RETURNS_A_NUMBER,
        &["got()"],
        "0",
        "    println!(\"{}\", rd77_closure_argument::got(&ctx));",
    );
}

#[test]
fn a_nullable_coalesce_fallback_keeps_its_nullish_kinds() {
    assert_node_parity(
        "rd77_nullable_fallback",
        NULLABLE_FALLBACK,
        &["got(null)", "got(3)"],
        "null\n3",
        "    println!(\"{}\", match rd77_nullable_fallback::got(&ctx, None) { Some(v) => v.to_string(), None => String::from(\"null\") });\n    println!(\"{}\", match rd77_nullable_fallback::got(&ctx, Some(3.0)) { Some(v) => v.to_string(), None => String::from(\"null\") });",
    );
}

#[test]
fn a_numeric_coalesce_fallback_keeps_the_numeric_join() {
    assert_node_parity(
        "rd77_numeric_fallback",
        NUMERIC_FALLBACK,
        &["got(null)", "got(2.5)"],
        "0\n2.5",
        "    println!(\"{}\", rd77_numeric_fallback::got(&ctx, None));\n    println!(\"{}\", rd77_numeric_fallback::got(&ctx, Some(2.5)));",
    );
}

#[test]
fn an_undefined_coalesce_fallback_keeps_its_nullish_kinds() {
    assert_node_parity(
        "rd77_undefined_fallback",
        UNDEFINED_FALLBACK,
        &["got(null)", "got(undefined)", "got(4)"],
        "undefined\nundefined\n4",
        "    println!(\"{}\", match rd77_undefined_fallback::got(&ctx, None) { Some(v) => v.to_string(), None => String::from(\"undefined\") });\n    println!(\"{}\", match rd77_undefined_fallback::got(&ctx, None) { Some(v) => v.to_string(), None => String::from(\"undefined\") });\n    println!(\"{}\", match rd77_undefined_fallback::got(&ctx, Some(4.0)) { Some(v) => v.to_string(), None => String::from(\"undefined\") });",
    );
}

#[test]
fn an_optional_coalesce_fallback_keeps_its_nullish_kinds() {
    assert_node_parity(
        "rd77_optional_fallback",
        OPTIONAL_FALLBACK,
        &["got(null, null)", "got(null, 3)", "got(2, null)"],
        "null\n3\n2",
        "    println!(\"{}\", match rd77_optional_fallback::got(&ctx, None, None) { Some(v) => v.to_string(), None => String::from(\"null\") });\n    println!(\"{}\", match rd77_optional_fallback::got(&ctx, None, Some(3.0)) { Some(v) => v.to_string(), None => String::from(\"null\") });\n    println!(\"{}\", match rd77_optional_fallback::got(&ctx, Some(2.0), None) { Some(v) => v.to_string(), None => String::from(\"null\") });",
    );
}

#[test]
fn a_nested_coalesce_keeps_its_nullish_kinds() {
    assert_node_parity(
        "rd77_nested_coalesce",
        NESTED_COALESCE,
        &["got(null)", "got(5)"],
        "null\n5",
        "    println!(\"{}\", match rd77_nested_coalesce::got(&ctx, None) { Some(v) => v.to_string(), None => String::from(\"null\") });\n    println!(\"{}\", match rd77_nested_coalesce::got(&ctx, Some(5.0)) { Some(v) => v.to_string(), None => String::from(\"null\") });",
    );
}
