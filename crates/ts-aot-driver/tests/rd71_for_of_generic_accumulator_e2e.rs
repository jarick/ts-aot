use std::fmt::Write;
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

fn preamble(body: &str) -> String {
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\nstruct NoHost;\nimpl Host for NoHost {{}}\n\n\
         fn main() {{\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n{body}}}\n"
    )
}

fn run_prints(package: &str, rust: &str, calls: &[&str]) -> String {
    let mut body = String::new();
    for call in calls {
        let _ = writeln!(body, "    println!(\"{{}}\", {call});");
    }
    run_generated_crate(package, rust, &preamble(&body))
}

fn node_fixture(label: &str, source: &str, prints: &str) -> std::process::Output {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_rd71_node_{}_{}_{}",
        std::process::id(),
        label,
        counter
    ));
    std::fs::create_dir_all(&dir).expect("create the node fixture directory");
    let _directory = NodeFixtureDirectory(dir.clone());
    let file = dir.join("fixture.ts");
    std::fs::write(&file, format!("{source}\n{prints}")).expect("write the node fixture");
    std::process::Command::new("node")
        .arg("--experimental-strip-types")
        .arg(&file)
        .output()
        .expect("run node --experimental-strip-types")
}

fn node_prints(label: &str, source: &str, prints: &str) -> String {
    let output = node_fixture(label, source, prints);
    assert!(
        output.status.success(),
        "{label}: node --experimental-strip-types must run the fixture;\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

const UNANNOTATED_ACCUMULATOR: &str = r"
function* gen<T>(x: T): Generator<T> { yield x; }
export function got(): number {
    let n = 0;
    for (const x of gen(1.5)) { n = n + x; }
    return n;
}
";

const ANNOTATED_ACCUMULATOR: &str = r"
function* gen<T>(x: T): Generator<T> { yield x; }
export function got(): number {
    let n: number = 0;
    for (const x of gen(1.5)) { n = n + x; }
    return n;
}
";

const CONCRETE_FLOAT_GENERATOR: &str = r"
function* g(): Generator<number> { yield 1; yield 2; }
export function got(): number {
    let n: i64 = 0;
    for (const x of g()) { n = n + x; }
    return n;
}
";

const INFERRED_FLOAT_GLOBAL: &str = r"
let total = 0;
function sum<T>(xs: T): number { for (const x of xs) { total = total + x; } return total; }
export function got(): number { const xs: number[] | undefined = [1.5, 2.25]; return sum(xs); }
";

const INFERRED_FLOAT_FIELD: &str = r"
class C {
    v = 0;
    add<T>(xs: T): number { for (const x of xs) { this.v = this.v + x; } return this.v; }
}
export function got(): number { const c = new C(); const xs: number[] | undefined = [1.5, 2.25]; return c.add(xs); }
";

const INFERRED_INTEGER_GLOBAL: &str = r"
let total = 0;
function sum<T>(xs: T): number { for (const x of xs) { total = total + x; } return total; }
export function got(): number { const xs: i64[] = [1, 2, 3]; return sum(xs); }
";

const ABSENT_TERNARY_ITERAND: &str = r"
export function f(): number {
    const xs: number[] | undefined = undefined;
    const ys: number[] | undefined = undefined;
    for (const x of (false ? xs : ys)) { }
    return 0;
}
";

const ABSENT_ALIAS_ITERAND: &str = r"
export function f(): number {
    const xs: number[] | undefined = undefined;
    const alias = xs;
    for (const x of alias) { }
    return 0;
}
";

#[test]
fn an_unannotated_accumulator_over_a_generic_float_generator_keeps_the_fraction() {
    let expected = node_prints(
        "rd71_unannotated",
        UNANNOTATED_ACCUMULATOR,
        "console.log(got());",
    );
    assert_eq!(expected, "1.5");
    let rust = emitted(UNANNOTATED_ACCUMULATOR);
    assert!(
        compact(&rust).contains("letmutn:f64=0.0;"),
        "an inferred accumulator must be widened instead of refused; got:\n{rust}"
    );
    let stdout = run_prints("rd71_unannotated", &rust, &["rd71_unannotated::got(&ctx)"]);
    assert_eq!(
        stdout.trim(),
        expected,
        "the widened accumulator must print node's value; rust:\n{rust}"
    );
}

#[test]
fn an_annotated_number_accumulator_over_a_generic_float_generator_keeps_the_fraction() {
    let expected = node_prints(
        "rd71_annotated_number",
        ANNOTATED_ACCUMULATOR,
        "console.log(got());",
    );
    assert_eq!(expected, "1.5");
    let rust = emitted(ANNOTATED_ACCUMULATOR);
    assert!(
        compact(&rust).contains("letmutn:f64=0.0;"),
        "`let n: number = 0` already names the fractional type, so it must not be refused; \
         got:\n{rust}"
    );
    let stdout = run_prints(
        "rd71_annotated_number",
        &rust,
        &["rd71_annotated_number::got(&ctx)"],
    );
    assert_eq!(stdout.trim(), expected, "rust:\n{rust}");
}

#[test]
fn an_annotated_integer_accumulator_over_a_concrete_float_generator_still_compiles() {
    let expected = node_prints(
        "rd71_concrete",
        CONCRETE_FLOAT_GENERATOR,
        "console.log(got());",
    );
    assert_eq!(expected, "3");
    let out = compile(CONCRETE_FLOAT_GENERATOR);
    assert!(
        !out.has_errors(),
        "a concrete `Generator<number>` has a known element type, so the source must compile; \
         got {:?}",
        out.diagnostics
    );
    let rust = out
        .rust_source
        .expect("emit-crate must populate rust_source");
    check_generated_crate("rd71_concrete", &rust);
    let stdout = run_prints("rd71_concrete", &rust, &["rd71_concrete::got(&ctx)"]);
    assert_eq!(stdout.trim(), expected, "rust:\n{rust}");
}

#[test]
fn an_inferred_global_over_a_generic_float_array_is_widened() {
    let expected = node_prints("rd71_global", INFERRED_FLOAT_GLOBAL, "console.log(got());");
    assert_eq!(
        expected, "3.75",
        "the fixture must be sensitive to truncation: an `i64` accumulator would print `3`"
    );
    let rust = emitted(INFERRED_FLOAT_GLOBAL);
    assert!(
        compact(&rust).contains("staticmuttotal:f64=0.0;"),
        "an inferred global accumulating a fractional element must widen to f64; got:\n{rust}"
    );
    assert!(
        !compact(&rust).contains("staticmuttotal:i64"),
        "the global must not keep its integer type; got:\n{rust}"
    );
    let stdout = run_prints("rd71_global", &rust, &["rd71_global::got(&ctx)"]);
    assert_eq!(
        stdout.trim(),
        expected,
        "the widened global must print node's value; rust:\n{rust}"
    );
}

#[test]
fn an_inferred_class_field_over_a_generic_float_array_is_widened() {
    let expected = node_prints("rd71_field", INFERRED_FLOAT_FIELD, "console.log(got());");
    assert_eq!(
        expected, "3.75",
        "the fixture must be sensitive to truncation: an `i64` accumulator would print `3`"
    );
    let rust = emitted(INFERRED_FLOAT_FIELD);
    assert!(
        compact(&rust).contains("pubv:::std::rc::Rc<::core::cell::RefCell<f64>>"),
        "an inferred field accumulating a fractional element must widen to f64; got:\n{rust}"
    );
    let stdout = run_prints("rd71_field", &rust, &["rd71_field::got(&ctx)"]);
    assert_eq!(
        stdout.trim(),
        expected,
        "the widened field must print node's value; rust:\n{rust}"
    );
}

#[test]
fn an_inferred_integer_global_stays_an_integer() {
    let expected = node_prints(
        "rd71_integer_global",
        INFERRED_INTEGER_GLOBAL,
        "console.log(got());",
    );
    assert_eq!(expected, "6");
    let rust = emitted(INFERRED_INTEGER_GLOBAL);
    assert!(
        compact(&rust).contains("staticmuttotal:i64=0;"),
        "an integer element must not widen the inferred global; got:\n{rust}"
    );
    let stdout = run_prints(
        "rd71_integer_global",
        &rust,
        &["rd71_integer_global::got(&ctx)"],
    );
    assert_eq!(stdout.trim(), expected, "rust:\n{rust}");
}

#[test]
fn an_absent_ternary_optional_iterand_throws_without_leaking_a_temporary() {
    let node = node_fixture(
        "rd71_absent_ternary",
        ABSENT_TERNARY_ITERAND,
        "console.log(f());",
    );
    assert!(
        !node.status.success(),
        "node must reject the iteration over an absent optional array"
    );
    let node_stderr = String::from_utf8_lossy(&node.stderr);
    assert!(
        node_stderr.contains("is not iterable"),
        "node must report its TypeError; stderr:\n{node_stderr}"
    );
    let rust = emitted(ABSENT_TERNARY_ITERAND);
    assert!(
        compact(&rust).contains("TypeError:undefinedisnotiterable"),
        "an anonymous iterand must fall back to the AOT absent value; got:\n{rust}"
    );
    let output = run_generated_crate_output(
        "rd71_absent_ternary",
        &rust,
        &preamble("    println!(\"{}\", rd71_absent_ternary::f(&ctx));\n"),
    );
    assert!(
        !output.status.success(),
        "the generated crate must abort like node instead of printing a value"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("TypeError: undefined is not iterable"),
        "the absent iterand must keep the AOT absent value; stderr:\n{stderr}"
    );
    assert!(
        !stderr.contains("__tmp") && !stderr.contains("__local"),
        "the TypeError must never leak an internal temporary name; stderr:\n{stderr}"
    );
}

#[test]
fn an_absent_named_alias_iterand_keeps_the_user_name() {
    let node = node_fixture(
        "rd71_absent_alias",
        ABSENT_ALIAS_ITERAND,
        "console.log(f());",
    );
    assert!(
        !node.status.success(),
        "node must reject the alias iteration"
    );
    let node_stderr = String::from_utf8_lossy(&node.stderr);
    assert!(
        node_stderr.contains("TypeError: alias is not iterable"),
        "node must name the alias; stderr:\n{node_stderr}"
    );
    let rust = emitted(ABSENT_ALIAS_ITERAND);
    let output = run_generated_crate_output(
        "rd71_absent_alias",
        &rust,
        &preamble("    println!(\"{}\", rd71_absent_alias::f(&ctx));\n"),
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("TypeError: alias is not iterable"),
        "the generated crate must report node's TypeError naming the alias; stderr:\n{stderr}"
    );
}
