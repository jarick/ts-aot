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
        "ts_aot_fx_d7_node_{}_{}_{}",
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
    stderr
        .lines()
        .find(|line| line.contains("TypeError:") && line.contains("is not iterable"))
        .unwrap_or_else(|| {
            panic!("{label}: node must report an is-not-iterable TypeError; got:\n{stderr}")
        })
        .trim()
        .to_owned()
}

const SIBLING_FUNCTIONS: &str = r"
export function a(xs: number[] | undefined): number {
    const it = xs;
    for (const v of it) { }
    return 0;
}
export function b(ys: number[] | undefined): number {
    const jt = ys;
    for (const w of jt) { }
    return 0;
}
export function got(): number { return b(undefined); }
";

const PARAMETERLESS_BEFORE_PARAMETER: &str = r"
export function first(): number {
    const it: number[] | undefined = undefined;
    for (const v of it) { }
    return 0;
}
export function second(ys: number[] | undefined): number {
    for (const w of ys) { }
    return 0;
}
export function got(): number { return second(undefined); }
";

const SIBLING_CLOSURES: &str = r"
export function a(xs: number[] | undefined): number {
    const it = xs;
    const f = (): number => { for (const v of it) { } return 0; };
    return f();
}
export function b(ys: number[] | undefined): number {
    const jt = ys;
    const g = (): number => { for (const w of jt) { } return 0; };
    return g();
}
export function got(): number { return b(undefined); }
";

const SIBLING_GENERATOR: &str = r"
export function other(): number {
    const jt: number[] | undefined = undefined;
    for (const v of jt) { }
    return 0;
}
export function* gen(): Generator<number> {
    const it: number[] | undefined = undefined;
    for (const v of it) { }
    yield 0;
}
export function got(): number {
    const g = gen();
    for (const x of g) { }
    return 0;
}
";

const FIELD_ITERAND: &str = r"
class C { v: number[] | undefined = undefined; }
export function f(): number {
    const c = new C();
    for (const x of c.v) { }
    return 0;
}
";

const INDEX_ITERAND: &str = r"
export function f(): number {
    const arr: (number[] | undefined)[] = [undefined];
    for (const x of arr[0]) { }
    return 0;
}
";

const INDEX_VARIABLE_ITERAND: &str = r"
export function f(): number {
    const arr: (number[] | undefined)[] = [undefined];
    const i: number = 0;
    for (const x of arr[i]) { }
    return 0;
}
";

const TERNARY_NESTED_ELEMENT: &str = r"
export function f(): number {
    const xs: number[][] = [[1]];
    const ys: number[][] = [[2]];
    const flag: boolean = true;
    let n: number = 0;
    for (const x of (flag ? xs : ys)) { for (const y of x) { n = n + y; } }
    return n;
}
";

const CONCRETE_ELEMENT_ALIAS: &str = r"
let n: i64 = 0;
function* gen<T>(x: T): Generator<T> { yield 1; yield 2; }
export function f(): number { const arr: number[] = []; for (const v of gen(1.5)) { arr.push(v); } for (const x of arr) { n = n + x; } return n; }
";

#[test]
fn sibling_function_bodies_keep_their_own_source_names() {
    let expected = node_type_error("fx_d7_sibling", SIBLING_FUNCTIONS, "console.log(got());");
    assert!(
        expected.contains("TypeError: jt is not iterable"),
        "node must name `jt` for the second sibling; got: {expected}"
    );
    let rust = emitted(SIBLING_FUNCTIONS);
    let flat = compact(&rust);
    assert!(
        flat.contains("\"TypeError:jtisnotiterable\""),
        "the second body must carry its own name; got:\n{rust}"
    );
    assert!(
        flat.contains("\"TypeError:itisnotiterable\""),
        "the first body must keep its own name; got:\n{rust}"
    );
    let output = run_generated_crate_output(
        "fx_d7_sibling",
        &rust,
        &preamble("    println!(\"{}\", fx_d7_sibling::got(&ctx));\n"),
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
fn a_parameterless_function_before_a_parameter_function_keeps_both_names() {
    let expected = node_type_error(
        "fx_d7_reverse",
        PARAMETERLESS_BEFORE_PARAMETER,
        "console.log(got());",
    );
    assert!(
        expected.contains("TypeError: ys is not iterable"),
        "node must name the parameter `ys`; got: {expected}"
    );
    let rust = emitted(PARAMETERLESS_BEFORE_PARAMETER);
    let flat = compact(&rust);
    assert!(
        flat.contains("\"TypeError:ysisnotiterable\""),
        "the parameter must keep its own name when an earlier body declared the same id; got:\n{rust}"
    );
    let output = run_generated_crate_output(
        "fx_d7_reverse",
        &rust,
        &preamble("    println!(\"{}\", fx_d7_reverse::got(&ctx));\n"),
    );
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(&expected),
        "the generated crate must reproduce node's TypeError (`{expected}`); stderr:\n{stderr}"
    );
}

#[test]
fn a_nested_closure_keeps_the_enclosing_source_names() {
    let expected = node_type_error("fx_d7_closure", SIBLING_CLOSURES, "console.log(got());");
    assert!(
        expected.contains("TypeError: jt is not iterable"),
        "node must name the captured `jt`; got: {expected}"
    );
    let rust = emitted(SIBLING_CLOSURES);
    let flat = compact(&rust);
    assert!(
        flat.contains("\"TypeError:jtisnotiterable\""),
        "a closure must see the name its own enclosing body declared; got:\n{rust}"
    );
    assert!(
        flat.matches("TypeError:itisnotiterable").count() == 1,
        "exactly one body may carry the first body's name; got:\n{rust}"
    );
    assert!(
        flat.matches("TypeError:jtisnotiterable").count() == 1,
        "the second closure must carry its own name exactly once; got:\n{rust}"
    );
    let output = run_generated_crate_output(
        "fx_d7_closure",
        &rust,
        &preamble("    println!(\"{}\", fx_d7_closure::got(&ctx));\n"),
    );
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(&expected),
        "the generated crate must reproduce node's TypeError (`{expected}`); stderr:\n{stderr}"
    );
}

#[test]
fn a_generator_body_keeps_its_own_source_names() {
    let expected = node_type_error("fx_d7_generator", SIBLING_GENERATOR, "console.log(got());");
    assert!(
        expected.contains("TypeError: it is not iterable"),
        "node must name the generator's local `it`; got: {expected}"
    );
    let rust = emitted(SIBLING_GENERATOR);
    let flat = compact(&rust);
    assert!(
        flat.matches("TypeError:itisnotiterable").count() == 1,
        "the generator body must keep its own name exactly once; got:\n{rust}"
    );
    assert!(
        flat.matches("TypeError:jtisnotiterable").count() == 1,
        "only the earlier body may carry `jt`; got:\n{rust}"
    );
    let output = run_generated_crate_output(
        "fx_d7_generator",
        &rust,
        &preamble("    println!(\"{}\", fx_d7_generator::got(&ctx));\n"),
    );
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(&expected),
        "the generated crate must reproduce node's TypeError (`{expected}`); stderr:\n{stderr}"
    );
}

#[test]
fn a_field_iterand_names_the_source_expression() {
    let expected = node_type_error("fx_d7_field", FIELD_ITERAND, "console.log(f());");
    assert!(
        expected.contains("TypeError: c.v is not iterable"),
        "node must name the member expression; got: {expected}"
    );
    let rust = emitted(FIELD_ITERAND);
    assert!(
        compact(&rust).contains("\"TypeError:c.visnotiterable\""),
        "the emitted crate must carry the source expression; got:\n{rust}"
    );
    let output = run_generated_crate_output(
        "fx_d7_field",
        &rust,
        &preamble("    println!(\"{}\", fx_d7_field::f(&ctx));\n"),
    );
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(&expected),
        "the generated crate must reproduce node's TypeError (`{expected}`); stderr:\n{stderr}"
    );
}

#[test]
fn an_index_iterand_names_the_source_expression() {
    for (label, source, expression) in [
        ("fx_d7_index", INDEX_ITERAND, "arr[0]"),
        ("fx_d7_index_var", INDEX_VARIABLE_ITERAND, "arr[i]"),
    ] {
        let expected = node_type_error(label, source, "console.log(f());");
        assert!(
            expected.contains(&format!("TypeError: {expression} is not iterable")),
            "node must name `{expression}`; got: {expected}"
        );
        let rust = emitted(source);
        let flat = compact(&rust);
        let compact_expression: String =
            expression.chars().filter(|c| !c.is_whitespace()).collect();
        assert!(
            flat.contains(&format!("\"TypeError:{compact_expression}isnotiterable\"")),
            "the emitted crate must carry `{expression}`; got:\n{rust}"
        );
        assert!(
            !flat.contains("\"TypeError:undefinedisnotiterable\""),
            "an index iterand must not fall back to the anonymous message; got:\n{rust}"
        );
        let output = run_generated_crate_output(
            label,
            &rust,
            &preamble(&format!("    println!(\"{{}}\", {label}::f(&ctx));\n")),
        );
        assert!(!output.status.success());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains(&expected),
            "the generated crate must reproduce node's TypeError (`{expected}`); stderr:\n{stderr}"
        );
    }
}

#[test]
fn a_ternary_iterand_keeps_its_element_type() {
    let expected = node_prints("fx_d7_ternary", TERNARY_NESTED_ELEMENT, "console.log(f());");
    assert_eq!(
        expected, "1",
        "the fixture must reach the first branch of the ternary and sum the inner elements"
    );
    let rust = emitted(TERNARY_NESTED_ELEMENT);
    check_generated_crate("fx_d7_ternary", &rust);
    let stdout = run_prints("fx_d7_ternary", &rust, &["fx_d7_ternary::f(&ctx)"]);
    assert_eq!(
        stdout.trim(),
        expected,
        "the element type of a ternary iterand must reach the nested loop; rust:\n{rust}"
    );
}

#[test]
fn a_concrete_element_over_a_generic_generator_is_not_refused() {
    let expected = node_prints(
        "fx_d7_concrete_element",
        CONCRETE_ELEMENT_ALIAS,
        "console.log(f());",
    );
    assert_eq!(
        expected, "3",
        "the fixture must be integral so node and the truncated crate agree"
    );
    let out = compile(CONCRETE_ELEMENT_ALIAS);
    assert!(
        !out.has_errors(),
        "a concrete array element over a generic generator has a known element type, so the \
         source must compile; got {:?}",
        out.diagnostics
    );
    let rust = out
        .rust_source
        .expect("emit-crate must populate rust_source for an accepted source");
    check_generated_crate("fx_d7_concrete_element", &rust);
    let stdout = run_prints(
        "fx_d7_concrete_element",
        &rust,
        &["fx_d7_concrete_element::f(&ctx)"],
    );
    assert_eq!(
        stdout.trim(),
        expected,
        "an accepted source must build and print node's value; rust:\n{rust}"
    );
}
