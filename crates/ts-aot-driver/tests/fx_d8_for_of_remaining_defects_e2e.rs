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
        "ts_aot_fx_d8_node_{}_{}_{}",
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

const CALL_RESULT_ELEMENT: &str = r"
let n: i64 = 0;
function* gen<T>(x: T): Generator<T> { yield x; }
function toInt(v: number): i64 { return 3; }
export function got(): number { for (const x of gen(1.5)) { n = toInt(x); } return n; }
";

const OPTIONAL_CHAIN_ITERAND: &str = r"
class C { v: number[] | undefined = undefined; }
export function f(): number {
    const c: C | undefined = undefined;
    for (const x of c?.v) { }
    return 0;
}
";

const CALL_RESULT_FIELD_ITERAND: &str = r"
class C { v: number[] | undefined = undefined; }
function make(): C { return new C(); }
export function f(): number {
    for (const x of make().v) { }
    return 0;
}
";

const GLOBAL_INDEX_ITERAND: &str = r"
let gi: number = 0;
export function f(): number {
    const arr: (number[] | undefined)[] = [undefined];
    for (const x of arr[gi]) { }
    return 0;
}
";

const FIELD_INDEX_ITERAND: &str = r"
class C { i: number = 0; }
export function f(): number {
    const arr: (number[] | undefined)[] = [undefined];
    const c = new C();
    for (const x of arr[c.i]) { }
    return 0;
}
";

const CALL_ITERAND: &str = r"
function maybe(): number[] | undefined { return undefined; }
export function f(): number {
    for (const x of maybe()) { }
    return 0;
}
";

#[test]
fn a_concrete_call_result_over_a_deferred_generator_is_not_refused() {
    let expected = node_prints(
        "fx_d8_call_result",
        CALL_RESULT_ELEMENT,
        "console.log(got());",
    );
    assert_eq!(
        expected, "3",
        "node runs the concrete call result, so refusing the assignment would reject a valid \
         program"
    );
    let out = compile(CALL_RESULT_ELEMENT);
    assert!(
        !out.has_errors(),
        "the assigned value has a concrete integer type, so the source must compile; got {:?}",
        out.diagnostics
    );
    let rust = out
        .rust_source
        .expect("emit-crate must populate rust_source for an accepted source");
    check_generated_crate("fx_d8_call_result", &rust);
    let output = run_generated_crate_output(
        "fx_d8_call_result",
        &rust,
        &preamble("    println!(\"{}\", fx_d8_call_result::got(&ctx));\n"),
    );
    assert!(
        output.status.success(),
        "an accepted source must build and run;\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        expected,
        "the accepted source must print node's value; rust:\n{rust}"
    );
}

#[test]
fn an_absent_iterand_reproduces_the_node_message_for_every_shape() {
    for (label, source, expression) in [
        ("fx_d8_optional_chain", OPTIONAL_CHAIN_ITERAND, "undefined"),
        (
            "fx_d8_call_result_field",
            CALL_RESULT_FIELD_ITERAND,
            "make.v",
        ),
        ("fx_d8_global_index", GLOBAL_INDEX_ITERAND, "arr[gi]"),
        ("fx_d8_field_index", FIELD_INDEX_ITERAND, "arr[c.i]"),
        ("fx_d8_call", CALL_ITERAND, "maybe"),
    ] {
        let expected = node_type_error(label, source, "console.log(f());");
        assert!(
            expected.contains(expression),
            "{label}: node must name `{expression}`; got: {expected}"
        );
        let out = compile(source);
        assert!(
            !out.has_errors(),
            "{label}: the fixture must compile; got {:?}",
            out.diagnostics
        );
        let rust = out
            .rust_source
            .expect("emit-crate must populate rust_source");
        check_generated_crate(label, &rust);
        let output = run_generated_crate_output(
            label,
            &rust,
            &preamble(&format!("    println!(\"{{}}\", {label}::f(&ctx));\n")),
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
