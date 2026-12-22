use std::fmt::Write as _;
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
        "ts_aot_rd72_node_{}_{}_{}",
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

fn node_type_error(label: &str, source: &str, prints: &str) -> String {
    let output = node_fixture(label, source, prints);
    assert!(
        !output.status.success(),
        "{label}: node must reject the program with a TypeError"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    let line = stderr
        .lines()
        .find(|line| line.contains("TypeError:") && line.contains("is not iterable"))
        .unwrap_or_else(|| {
            panic!("{label}: node must report an is-not-iterable TypeError; got:\n{stderr}")
        });
    line.trim().to_owned()
}

const ABSENT_LOOP_BINDING_ITERAND: &str = r"
export function f(): number {
    const arr: (number[] | undefined)[] = [undefined];
    for (const a of arr) { for (const b of a) { } }
    return 0;
}
";

const SHADOWING_LOCAL_ITERAND: &str = r"
const x: number = 1;
export function h(x: number[] | undefined): number {
    for (const v of x) { }
    return 0;
}
export function got(): number { return h(undefined); }
";

const UNDERSCORE_PARAM_ITERAND: &str = r"
export function h(x: number, _: number[] | undefined): number {
    for (const v of _) { }
    return 0;
}
export function got(): number { return h(0, undefined); }
";

const PLAIN_PARAM_ITERANDS: &str = r"
export function present(xs: number[]): number {
    let n: number = 0;
    for (const x of xs) { n = n + x; }
    return n;
}
export function absent(xs: number[] | undefined): number {
    for (const x of xs) { }
    return 0;
}
export function got(): number { return present([1.5, 2.25]) + absent(undefined); }
";

const ABSENT_PARAM_CALLER: &str = r"
export function k(type: number[] | undefined): number { for (const v of type) { } return 1; }
export function got(): number { return k(undefined); }
";

const WIDENED_GLOBAL_GUARD: &str = r"
let total = 0;
function* gen<T>(x: T): Generator<T> { yield x; }
export function got(): number { for (const x of gen(1.5)) { total = total + x; } return total; }
";

const ANNOTATED_NUMBER_GLOBAL_GUARD: &str = r"
let total: number = 0;
function* gen<T>(x: T): Generator<T> { yield x; }
export function got(): number { for (const x of gen(1.5)) { total = total + x; } return total; }
";

const CONCRETE_GENERATOR_GUARD: &str = r"
function* g(): Generator<number> { yield 1; yield 2; }
export function got(): number {
    let n: i64 = 0;
    for (const x of g()) { n = n + x; }
    return n;
}
";

#[test]
fn an_absent_loop_binding_iterand_names_the_source_binding() {
    let expected = node_type_error(
        "rd72_absent_binding",
        ABSENT_LOOP_BINDING_ITERAND,
        "console.log(f());",
    );
    assert!(
        expected.contains("TypeError: a is not iterable"),
        "node must name the loop binding; got: {expected}"
    );
    let rust = emitted(ABSENT_LOOP_BINDING_ITERAND);
    let flat = compact(&rust);
    assert!(
        !flat.contains("TypeError:__for_of"),
        "the emitted crate must not embed a synthesized name in the TypeError text; got:\n{rust}"
    );
    assert!(
        flat.contains("\"TypeError:aisnotiterable\""),
        "the emitted crate must carry the source name in the TypeError text; got:\n{rust}"
    );
    let output = run_generated_crate_output(
        "rd72_absent_binding",
        &rust,
        &preamble("    println!(\"{}\", rd72_absent_binding::f(&ctx));\n"),
    );
    assert!(
        !output.status.success(),
        "the generated crate must abort like node instead of printing a value"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(&expected),
        "the generated crate must reproduce node's TypeError (`{expected}`); stderr:\n{stderr}"
    );
}

#[test]
fn a_reserved_word_parameter_iterand_keeps_the_source_name() {
    let expected = node_type_error("rd72_reserved", ABSENT_PARAM_CALLER, "console.log(got());");
    assert!(
        expected.contains("TypeError: type is not iterable"),
        "node must name the reserved-word parameter; got: {expected}"
    );
    let rust = emitted(ABSENT_PARAM_CALLER);
    assert!(
        compact(&rust).contains("type_:Option"),
        "a reserved-word parameter must still be emitted as `type_`; got:\n{rust}"
    );
    let output = run_generated_crate_output(
        "rd72_reserved",
        &rust,
        &preamble("    println!(\"{}\", rd72_reserved::got(&ctx));\n"),
    );
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(&expected),
        "the message must use the source name, not the emitted identifier; stderr:\n{stderr}"
    );
    assert!(
        !stderr.contains("type_ is not iterable"),
        "the emitted identifier must never reach the message; stderr:\n{stderr}"
    );
}

#[test]
fn a_shadowing_local_and_an_underscore_parameter_keep_their_source_names() {
    let shadow_source = SHADOWING_LOCAL_ITERAND;
    let expected = node_type_error("rd72_shadow", shadow_source, "console.log(got());");
    assert!(
        expected.contains("TypeError: x is not iterable"),
        "node must name the shadowing parameter `x`; got: {expected}"
    );
    let rust = emitted(shadow_source);
    let flat = compact(&rust);
    assert!(
        flat.contains("letx_:") || flat.contains("x_:Option"),
        "the shadowing parameter must be emitted with a collision-free identifier; got:\n{rust}"
    );
    let output = run_generated_crate_output(
        "rd72_shadow",
        &rust,
        &preamble("    println!(\"{}\", rd72_shadow::got(&ctx));\n"),
    );
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("TypeError: x is not iterable"),
        "the message must use the source name `x`; stderr:\n{stderr}"
    );

    let expected = node_type_error(
        "rd72_underscore",
        UNDERSCORE_PARAM_ITERAND,
        "console.log(got());",
    );
    let rust = emitted(UNDERSCORE_PARAM_ITERAND);
    let output = run_generated_crate_output(
        "rd72_underscore",
        &rust,
        &preamble("    println!(\"{}\", rd72_underscore::got(&ctx));\n"),
    );
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    let panic_line = stderr
        .lines()
        .find(|line| line.contains("is not iterable"))
        .unwrap_or_else(|| {
            panic!("the crate must panic with an is-not-iterable TypeError; stderr:\n{stderr}")
        });
    assert!(
        panic_line.contains(&expected) && !panic_line.contains("__tmp"),
        "a parameter literally named `_` must be reported as `_`; node says `{expected}`; \
         got: {panic_line}"
    );
}

#[test]
fn an_inferred_or_annotated_number_place_is_still_widened_instead_of_refused() {
    let expected = node_prints(
        "rd72_widened_global",
        WIDENED_GLOBAL_GUARD,
        "console.log(got());",
    );
    assert_eq!(expected, "1.5");
    let rust = emitted(WIDENED_GLOBAL_GUARD);
    assert!(
        compact(&rust).contains("staticmuttotal:f64=0.0;"),
        "an inferred global must be widened, not refused; got:\n{rust}"
    );
    let stdout = run_prints(
        "rd72_widened_global",
        &rust,
        &["rd72_widened_global::got(&ctx)"],
    );
    assert_eq!(stdout.trim(), expected, "rust:\n{rust}");

    let rust = emitted(ANNOTATED_NUMBER_GLOBAL_GUARD);
    assert!(
        compact(&rust).contains("staticmuttotal:f64=0.0;"),
        "an accumulator annotated `number` is already fractional, so it must not be refused; \
         got:\n{rust}"
    );
    let stdout = run_prints(
        "rd72_annotated_number",
        &rust,
        &["rd72_annotated_number::got(&ctx)"],
    );
    assert_eq!(stdout.trim(), expected, "rust:\n{rust}");

    let expected = node_prints(
        "rd72_concrete",
        CONCRETE_GENERATOR_GUARD,
        "console.log(got());",
    );
    assert_eq!(expected, "3");
    let out = compile(CONCRETE_GENERATOR_GUARD);
    assert!(
        !out.has_errors(),
        "a concrete `Generator<number>` has a known element type, so the source must compile; \
         got {:?}",
        out.diagnostics
    );
}

#[test]
fn a_non_refused_for_of_still_compiles_and_matches_node() {
    let expected = node_prints(
        "rd72_concrete_guard",
        CONCRETE_GENERATOR_GUARD,
        "console.log(got());",
    );
    let rust = emitted(CONCRETE_GENERATOR_GUARD);
    check_generated_crate("rd72_concrete_guard", &rust);
    let stdout = run_prints(
        "rd72_concrete_guard",
        &rust,
        &["rd72_concrete_guard::got(&ctx)"],
    );
    assert_eq!(stdout.trim(), expected, "rust:\n{rust}");
}

#[test]
fn a_plain_parameter_iterand_still_matches_node_in_both_arms() {
    let expected = node_type_error(
        "rd72_plain_param",
        PLAIN_PARAM_ITERANDS,
        "console.log(got());",
    );
    assert!(
        expected.contains("TypeError: xs is not iterable"),
        "node must name the absent parameter `xs`; got: {expected}"
    );
    let rust = emitted(PLAIN_PARAM_ITERANDS);
    let flat = compact(&rust);
    assert!(
        flat.contains("\"TypeError:xsisnotiterable\""),
        "the emitted crate must carry `xs` in the TypeError text; got:\n{rust}"
    );
    let output = run_generated_crate_output(
        "rd72_plain_param",
        &rust,
        &preamble("    println!(\"{}\", rd72_plain_param::got(&ctx));\n"),
    );
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    let panic_line = stderr
        .lines()
        .find(|line| line.contains("is not iterable"))
        .unwrap_or_else(|| panic!("the crate must panic; stderr:\n{stderr}"));
    assert_eq!(
        panic_line.trim(),
        expected,
        "a plain parameter is emitted under its own name, so the message must match node verbatim"
    );
}
