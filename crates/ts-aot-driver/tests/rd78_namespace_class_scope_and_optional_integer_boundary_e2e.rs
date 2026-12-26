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
        "ts_aot_rd78_node_{}_{}_{}",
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

const NAMESPACE_WRAPPER_CLASS: &str = "
namespace N {
  export class Iterator<T> { v: number; constructor(v: number) { this.v = v; } }
  export type Other<T> = number;
}
function h(x: Iterator<number>): number { return x; }
export function got(): number { return h(1); }
";

const NAMESPACE_CLASS: &str = "
namespace N {
  export class Foo<T> { v: number; constructor(v: number) { this.v = v; } }
  export type Other<T> = number;
}
function h(x: Foo<number>): number { return x.v; }
export function got(): number { return h(new N.Foo(5)); }
";

const BLOCK_SCOPED_ITERATOR_CLASS: &str = "
export function got(): number {
  class Iterator<T> { v: number; constructor(v: number) { this.v = v; } }
  function h(x: Iterator<number>): number { return x.v; }
  return h(new Iterator(5));
}
";

const OPTIONAL_INTEGER_CLOSURE: &str = "
function* gen(x: number): Generator<number> { yield x; }
let n: i64 = 0;
export function got(): i64 {
  for (const v of gen(1.5)) { n = n + v; }
  const read = (): i64 | null => { return n; };
  const r = read();
  if (r === null) { return -1; }
  return r!;
}
";

const UNDEFINED_INTEGER_CLOSURE: &str = "
function* gen(x: number): Generator<number> { yield x; }
let n: i64 = 0;
export function got(): i64 {
  for (const v of gen(1.5)) { n = n + v; }
  const read = (): i64 | undefined => { return n; };
  const r = read();
  if (r === undefined) { return -1; }
  return r!;
}
";

const OPTIONAL_INTEGER_ALIAS_CLOSURE: &str = "
type MaybeInt = i64 | null;
function* gen(x: number): Generator<number> { yield x; }
let n: i64 = 0;
export function got(): i64 {
  for (const v of gen(1.5)) { n = n + v; }
  const read = (): MaybeInt => { return n; };
  const r = read();
  if (r === null) { return -1; }
  return r!;
}
";

const NULLABLE_NUMBER_CLOSURE: &str = "
function* gen(x: number): Generator<number> { yield x; }
let n: i64 = 0;
export function got(): number {
  for (const v of gen(1.5)) { n = n + v; }
  const read = (): number | null => { return n; };
  const r = read();
  if (r === null) { return -1; }
  return r!;
}
";

const OPTIONAL_INTEGER_LET: &str = "
function* gen(x: number): Generator<number> { yield x; }
let n: i64 = 0;
export function got(): i64 {
  for (const v of gen(1.5)) { n = n + v; }
  let y: i64 | null = n;
  if (y === null) { return -1; }
  return y!;
}
";

const UNWIDENED_OPTIONAL_INTEGER_CLOSURE: &str = "
export function got(): number {
  const read = (): i64 | null => { return 3; };
  const r = read();
  if (r === null) { return -1; }
  return r as number;
}
";

#[test]
fn a_namespace_scoped_wrapper_class_does_not_shadow_the_wrapper() {
    assert_refused(
        "rd78_namespace_wrapper_class",
        NAMESPACE_WRAPPER_CLASS,
        "E0401",
    );
}

#[test]
fn a_namespace_scoped_class_is_not_visible_at_module_scope() {
    let out = compile(NAMESPACE_CLASS);
    assert!(
        out.has_errors(),
        "a class declared inside a namespace must not resolve by its unqualified name at module \
         scope; got {:?}",
        out.diagnostics
    );
    assert!(
        out.rust_source.is_none(),
        "a refused source must not emit a crate"
    );
}

#[test]
fn a_block_scoped_generator_wrapper_class_is_not_a_wrapper() {
    assert_node_parity(
        "rd78_block_scoped_iterator",
        BLOCK_SCOPED_ITERATOR_CLASS,
        &["got()"],
        "5",
        "    println!(\"{}\", rd78_block_scoped_iterator::got(&ctx));",
    );
}

#[test]
fn an_optional_integer_closure_return_is_refused() {
    assert_refused(
        "rd78_optional_integer_closure",
        OPTIONAL_INTEGER_CLOSURE,
        "E0518",
    );
}

#[test]
fn an_undefined_integer_closure_return_is_refused() {
    assert_refused(
        "rd78_undefined_integer_closure",
        UNDEFINED_INTEGER_CLOSURE,
        "E0518",
    );
}

#[test]
fn an_optional_integer_alias_closure_return_is_refused() {
    assert_refused(
        "rd78_optional_integer_alias_closure",
        OPTIONAL_INTEGER_ALIAS_CLOSURE,
        "E0518",
    );
}

#[test]
fn an_optional_integer_let_is_refused() {
    assert_refused("rd78_optional_integer_let", OPTIONAL_INTEGER_LET, "E0518");
}

#[test]
fn a_nullable_number_closure_return_is_accepted() {
    assert_node_parity(
        "rd78_nullable_number_closure",
        NULLABLE_NUMBER_CLOSURE,
        &["got()"],
        "1.5",
        "    println!(\"{}\", rd78_nullable_number_closure::got(&ctx));",
    );
}

#[test]
fn an_unwidened_optional_integer_closure_return_is_accepted() {
    assert_node_parity(
        "rd78_unwidened_optional_integer_closure",
        UNWIDENED_OPTIONAL_INTEGER_CLOSURE,
        &["got()"],
        "3",
        "    println!(\"{}\", rd78_unwidened_optional_integer_closure::got(&ctx));",
    );
}
