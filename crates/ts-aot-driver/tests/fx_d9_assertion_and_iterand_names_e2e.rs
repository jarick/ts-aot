use std::sync::atomic::{AtomicU64, Ordering};

use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};
use ts_aot_test_support::{check_generated_crate, run_generated_crate_output};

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

fn preamble(body: &str) -> String {
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\nstruct NoHost;\nimpl Host for NoHost {{}}\n\n\
         fn main() {{\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n{body}}}\n"
    )
}

fn node_output(label: &str, source: &str, prints: &str) -> std::process::Output {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_fx_d9_node_{}_{}_{}",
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
    let output = node_output(label, source, prints);
    assert!(
        output.status.success(),
        "{label}: node --experimental-strip-types must run the fixture;\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn type_error_line(text: &str) -> String {
    let Some(line) = text.lines().find(|line| line.contains("TypeError:")) else {
        panic!("no TypeError line in:\n{text}");
    };
    let start = line
        .find("TypeError:")
        .expect("the line carries the marker");
    line[start..].trim().to_owned()
}

fn node_type_error(label: &str, source: &str, prints: &str) -> String {
    let output = node_output(label, source, prints);
    assert!(
        !output.status.success(),
        "{label}: node must reject the program with a TypeError"
    );
    type_error_line(&String::from_utf8_lossy(&output.stderr))
}

fn node_strip_rejection(label: &str, source: &str, prints: &str) -> String {
    let output = node_output(label, source, prints);
    assert!(
        !output.status.success(),
        "{label}: node cannot strip this fixture, so it must not run it"
    );
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn emitted_type_errors(rust: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut remaining = rust;
    while let Some(start) = remaining.find("\"TypeError: ") {
        let text = &remaining[start + 1..];
        let Some(end) = text.find('"') else {
            break;
        };
        out.push(text[..end].to_owned());
        remaining = &text[end..];
    }
    out
}

const CONCRETE_AS_ASSERTION: &str = r"
let n: i64 = 0;
function* gen<T>(x: T): Generator<T> { yield x; }
function toInt(v: number): i64 { return 2; }
export function got(): number { for (const x of gen(1.5)) { n = toInt(x) as i64; } return n; }
";

const CONCRETE_ANGLE_ASSERTION: &str = r"
let n: i64 = 0;
function* gen<T>(x: T): Generator<T> { yield x; }
function toInt(v: number): i64 { return 2; }
export function got(): number { for (const x of gen(1.5)) { n = <i64>toInt(x); } return n; }
";

const METHOD_RECEIVER_ITERAND: &str = r"
class C { m(): number[] | undefined { return undefined; } }
export function f(): number {
    const o = new C();
    for (const x of o.m()) { }
    return 0;
}
export function got(): number { return f(); }
";

const THIS_METHOD_ITERAND: &str = r"
class C {
    m(): number[] | undefined { return undefined; }
    run(): number {
        for (const x of this.m()) { }
        return 0;
    }
}
export function got(): number { return new C().run(); }
";

const NARROWED_INDEX_ITERAND: &str = r"
function idx(): number { return 0; }
export function f(): number {
    const arr: (number[] | undefined)[] = [undefined];
    let gi = 0;
    gi = idx();
    for (const x of arr[gi]) { }
    return 0;
}
export function got(): number { return f(); }
";

const NAMESPACED_FUNCTION_ITERAND: &str = r"
namespace ns {
    export function maybe(): number[] | undefined { return undefined; }
}
export function f(): number {
    for (const x of ns.maybe()) { }
    return 0;
}
export function got(): number { return f(); }
";

#[test]
fn an_assertion_over_a_concrete_integer_result_is_still_accepted_and_matches_node() {
    let expected = node_prints(
        "fx_d9_concrete_as_oracle",
        CONCRETE_AS_ASSERTION,
        "console.log(got());",
    );
    assert_eq!(
        expected, "2",
        "the concrete call result keeps its integer value in node"
    );
    for (label, source) in [
        ("fx_d9_concrete_as", CONCRETE_AS_ASSERTION),
        ("fx_d9_concrete_angle", CONCRETE_ANGLE_ASSERTION),
    ] {
        let out = compile(source);
        assert!(
            !out.has_errors(),
            "{label}: an assertion over a concrete integer result must compile; got {:?}",
            out.diagnostics
        );
        let rust = out
            .rust_source
            .expect("emit-crate must populate rust_source for an accepted source");
        check_generated_crate(label, &rust);
        let output = run_generated_crate_output(
            label,
            &rust,
            &preamble(&format!("    println!(\"{{}}\", {label}::got(&ctx));\n")),
        );
        assert!(
            output.status.success(),
            "{label}: an accepted source must build and run;\nstderr:\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&output.stdout).trim(),
            expected,
            "{label}: the accepted source must print node's value; rust:\n{rust}"
        );
    }
}

#[test]
fn a_method_call_iterand_names_the_receiver_path() {
    for (label, source, expression, entry) in [
        ("fx_d9_method_receiver", METHOD_RECEIVER_ITERAND, "o.m", "f"),
        ("fx_d9_this_receiver", THIS_METHOD_ITERAND, "this.m", "got"),
    ] {
        let expected = node_type_error(label, source, &format!("console.log({entry}());"));
        assert!(
            expected.contains(expression),
            "{label}: node must name `{expression}`; got: {expected}"
        );
        let rust = emitted(source);
        let messages = emitted_type_errors(&rust);
        assert_eq!(
            messages,
            vec![expected.clone()],
            "{label}: the emitted crate must carry node's message verbatim; rust:\n{rust}"
        );
        assert!(
            !messages[0].contains("::"),
            "{label}: a qualified internal name must never reach the message; got {}",
            messages[0]
        );
        assert!(
            !rust.contains("C::m"),
            "{label}: the crate must not embed the internal qualified name; rust:\n{rust}"
        );
        check_generated_crate(label, &rust);
        let output = run_generated_crate_output(
            label,
            &rust,
            &preamble(&format!(
                "    println!(\"{{}}\", {label}::{entry}(&ctx));\n"
            )),
        );
        assert!(
            !output.status.success(),
            "{label}: the crate must abort like node instead of printing a value"
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(
            type_error_line(&stderr),
            expected,
            "{label}: the generated crate must reproduce node's TypeError; rust:\n{rust}"
        );
    }
}

#[test]
fn a_narrowed_index_iterand_names_the_source_binding() {
    let expected = node_type_error(
        "fx_d9_narrowed_index",
        NARROWED_INDEX_ITERAND,
        "console.log(f());",
    );
    assert!(
        expected.contains("arr[gi]"),
        "node must name the source binding inside the subscript; got: {expected}"
    );
    let rust = emitted(NARROWED_INDEX_ITERAND);
    let messages = emitted_type_errors(&rust);
    assert_eq!(
        messages,
        vec![expected.clone()],
        "the emitted crate must carry the source name; rust:\n{rust}"
    );
    assert!(
        !messages[0].contains("_narrowed") && !messages[0].contains("__"),
        "a synthesized binding must never reach the message; got {}",
        messages[0]
    );
    check_generated_crate("fx_d9_narrowed_index", &rust);
    let output = run_generated_crate_output(
        "fx_d9_narrowed_index",
        &rust,
        &preamble("    println!(\"{}\", fx_d9_narrowed_index::f(&ctx));\n"),
    );
    assert!(
        !output.status.success(),
        "the crate must abort like node instead of printing a value"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        type_error_line(&stderr),
        expected,
        "the generated crate must reproduce node's TypeError; rust:\n{rust}"
    );
}

#[test]
fn a_namespaced_function_iterand_uses_the_source_path() {
    let rejection = node_strip_rejection(
        "fx_d9_namespace_oracle",
        NAMESPACED_FUNCTION_ITERAND,
        "console.log(f());",
    );
    assert!(
        rejection.contains("ERR_UNSUPPORTED_TYPESCRIPT_SYNTAX"),
        "node strips no namespace declaration, so it has no equivalent for this fixture; \
         got:\n{rejection}"
    );
    let expected =
        "TypeError: ns.maybe is not a function or its return value is not iterable".to_owned();
    let rust = emitted(NAMESPACED_FUNCTION_ITERAND);
    let messages = emitted_type_errors(&rust);
    assert_eq!(
        messages,
        vec![expected.clone()],
        "a namespaced callee must be reported as the source path; rust:\n{rust}"
    );
    assert!(
        !messages[0].contains("::"),
        "the internal qualified name must never reach the message; got {}",
        messages[0]
    );
    check_generated_crate("fx_d9_namespace", &rust);
    let output = run_generated_crate_output(
        "fx_d9_namespace",
        &rust,
        &preamble("    println!(\"{}\", fx_d9_namespace::f(&ctx));\n"),
    );
    assert!(
        !output.status.success(),
        "the crate must abort instead of printing a value"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        type_error_line(&stderr),
        expected,
        "the generated crate must carry the source path; rust:\n{rust}"
    );
}
