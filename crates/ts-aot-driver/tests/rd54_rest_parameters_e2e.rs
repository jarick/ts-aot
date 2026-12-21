use std::sync::atomic::{AtomicU64, Ordering};

use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};
use ts_aot_test_support::run_generated_crate;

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

fn rust_of(source: &str) -> String {
    let out = compile(source);
    assert!(
        !out.has_errors(),
        "must compile through the full pipeline; got {:?}",
        out.diagnostics
    );
    out.rust_source
        .expect("emit-crate must populate rust_source")
}

fn main_that_prints(package: &str) -> String {
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\n\
         struct NoHost;\n\
         impl Host for NoHost {{}}\n\n\
         fn main() {{\n    \
         let host = NoHost;\n    \
         let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    \
         println!(\"{{}}\", {package}::got(&ctx));\n}}\n"
    )
}

fn node_prints(label: &str, source: &str) -> String {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_rd54_rest_{}_{}_{}",
        std::process::id(),
        label,
        counter
    ));
    std::fs::create_dir_all(&dir).expect("create the node fixture directory");
    let _directory = NodeFixtureDirectory(dir.clone());
    let file = dir.join("fixture.ts");
    std::fs::write(&file, format!("{source}\nconsole.log(String(got()));\n"))
        .expect("write the node fixture");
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

fn run_and_normalize(label: &str, source: &str, expected: &str) {
    assert_eq!(
        node_prints(label, source),
        expected,
        "{label}: `node --experimental-strip-types` v26.13.1 prints {expected} for this source"
    );
    let rust = rust_of(source);
    let stdout = run_generated_crate(label, &rust, &main_that_prints(label));
    let printed = stdout.lines().last().unwrap_or_default().trim().to_owned();
    assert_eq!(
        printed, expected,
        "{label}: the generated crate must print {expected}; got `{printed}` with stdout:\n{stdout}"
    );
}

fn assert_refused_with(label: &str, source: &str, expected_code: &str, node_value: &str) -> String {
    assert_eq!(
        node_prints(label, source),
        node_value,
        "{label}: `node --experimental-strip-types` v26.13.1 prints {node_value} for this source, \
         which this target cannot reproduce, so the source must be refused"
    );
    let out = compile(source);
    let message = out
        .diagnostics
        .errors()
        .find(|diagnostic| diagnostic.code.as_str() == expected_code)
        .map_or_else(
            || {
                panic!(
                    "{label}: the source must be refused with {expected_code}; got {:?}",
                    out.diagnostics
                )
            },
            |diagnostic| diagnostic.message.clone(),
        );
    assert!(
        out.rust_source.is_none(),
        "{label}: a refused source must not emit Rust; got:\n{:?}",
        out.rust_source
    );
    message
}

const PLAIN_FIXED_PLUS_REST: &str = "function f(a: number, ...rest: number[]): number { return a + rest.length; }\n\
     function g(...rest: number[]): number { return rest.length; }\n\
     export function got(): number {\n    \
     let total = 0;\n    \
     total = total + f(1) * 100000;\n    \
     total = total + f(1, 2) * 10000;\n    \
     total = total + f(1, 2, 3) * 1000;\n    \
     total = total + g() * 100;\n    \
     total = total + g(1, 2, 3);\n    \
     return total;\n\
     }\n";

const REST_ITERATION_AND_INDEXING: &str = "function h(a: number, ...rest: number[]): number { let s = 0; for (const v of rest) { s = s + v; } return s; }\n\
     function k(a: number, ...rest: number[]): number { return rest[0]; }\n\
     export function got(): number {\n    \
     let total = 0;\n    \
     total = total + h(1, 2, 3) * 1000;\n    \
     total = total + h(1) * 100;\n    \
     total = total + h(1, 4, 5, 6) * 10;\n    \
     total = total + k(9, 4);\n    \
     total = total + k(9, 4, 5);\n    \
     return total;\n\
     }\n";

const REST_ARRAY_OPERATIONS: &str = "function collect(...rest: number[]): number[] { rest.push(10); return rest; }\n\
     function total(values: number[]): number { let s = 0; for (const v of values) { s = s + v; } return s; }\n\
     function count(...rest: number[]): number { return rest.length; }\n\
     export function got(): number {\n    \
     let pushed = collect(1, 2);\n    \
     let empty = collect();\n    \
     return total(pushed) * 1000 + total(empty) * 100 + count(1, 2, 3, 4);\n\
     }\n";

const REST_SPREAD_INTO_CALL: &str = "function f(a: number, ...rest: number[]): number { return a + rest.length; }\n\
     function g(...rest: number[]): number { return rest.length; }\n\
     export function got(): number {\n    \
     const values: number[] = [1, 2, 3];\n    \
     const none: number[] = [];\n    \
     let total = 0;\n    \
     total = total + g(...values) * 1000;\n    \
     total = total + g(...none) * 100;\n    \
     total = total + f(5, ...values);\n    \
     return total;\n\
     }\n";

const REST_IN_ARROW_AND_CLOSURE: &str = "export function got(): number {\n    \
     const direct = (a: number, ...rest: number[]): number => a + rest.length;\n    \
     const base = 7;\n    \
     const capturing = (a: number, ...rest: number[]): number => a + rest.length + base;\n    \
     return direct(1, 2, 3) * 1000 + capturing(1, 2);\n\
     }\n";

const REST_IN_CLASS_METHODS: &str = "class Box {\n    \
     m(a: number, ...rest: number[]): number { return a + rest.length; }\n    \
     static s(a: number, ...rest: number[]): number { return a * 100 + rest.length; }\n\
     }\n\
     export function got(): number {\n    \
     const b = new Box();\n    \
     return b.m(1, 2, 3) * 1000 + Box.s(2, 9, 9);\n\
     }\n";

const REST_IN_LOCAL_CLASS_METHODS: &str = "export function got(): number {\n    \
     class Local {\n        \
     m(a: number, ...rest: number[]): number { return a + rest.length; }\n        \
     static s(a: number, ...rest: number[]): number { return a * 100 + rest.length; }\n    \
     }\n    \
     const b = new Local();\n    \
     return b.m(1, 2, 3) * 1000 + Local.s(2, 9, 9);\n\
     }\n";

const REST_IN_TAGGED_TEMPLATE: &str = "function tagRest(s: string[], ...v: number[]): number { return s.length * 100 + v.length; }\n\
     export function got(): number {\n    \
     let first = tagRest`ab` * 1000;\n    \
     let second = tagRest`a${1}b`;\n    \
     return first + second;\n\
     }\n";

const OPTIONAL_FIXED_BEFORE_REST: &str = "function f(a: number, b: number = 5, ...rest: number[]): number { return a + b + rest.length; }\n\
     export function got(): number {\n    \
     let total = 0;\n    \
     total = total + f(1) * 100;\n    \
     total = total + f(1, 2) * 10;\n    \
     total = total + f(1, 2, 3);\n    \
     return total;\n\
     }\n";

const TYPED_ELEMENT_REST: &str = "function halves(...rest: i64[]): i64 { return rest[0] + rest.length; }\n\
     function words(...rest: string[]): number { return rest.length; }\n\
     export function got(): number {\n    \
     let total = 0;\n    \
     total = total + halves(4, 5, 6);\n    \
     total = total + words(\"a\", \"b\");\n    \
     return total;\n\
     }\n";

const DISPATCH_TABLE_REST: &str = "export function f(a: number, ...rest: number[]): number { return a + rest.length * 10; }\n\
     export function got(): number { return f(1, 2, 3); }\n";

#[test]
fn rd54_rest_plain_calls_match_node() {
    run_and_normalize("rd54_rest_plain", PLAIN_FIXED_PLUS_REST, "123003");
}

#[test]
fn rd54_rest_iteration_and_indexing_match_node() {
    run_and_normalize("rd54_rest_iter", REST_ITERATION_AND_INDEXING, "5158");
}

#[test]
fn rd54_rest_array_operations_match_node() {
    run_and_normalize("rd54_rest_array_ops", REST_ARRAY_OPERATIONS, "14004");
}

#[test]
fn rd54_rest_spread_into_call_matches_node() {
    run_and_normalize("rd54_rest_spread", REST_SPREAD_INTO_CALL, "3008");
}

#[test]
fn rd54_rest_in_arrow_and_closure_matches_node() {
    run_and_normalize("rd54_rest_arrow", REST_IN_ARROW_AND_CLOSURE, "3009");
}

#[test]
fn rd54_rest_in_class_methods_match_node() {
    run_and_normalize("rd54_rest_methods", REST_IN_CLASS_METHODS, "3202");
}

#[test]
fn rd54_rest_in_local_class_methods_match_node() {
    run_and_normalize(
        "rd54_rest_local_methods",
        REST_IN_LOCAL_CLASS_METHODS,
        "3202",
    );
}

#[test]
fn rd54_rest_in_tagged_template_matches_node() {
    run_and_normalize("rd54_rest_tag", REST_IN_TAGGED_TEMPLATE, "100201");
}

#[test]
fn rd54_rest_after_optional_fixed_matches_node() {
    run_and_normalize("rd54_rest_optional", OPTIONAL_FIXED_BEFORE_REST, "634");
}

#[test]
fn rd54_rest_typed_elements_match_node() {
    run_and_normalize("rd54_rest_typed", TYPED_ELEMENT_REST, "9");
}

#[test]
fn rd54_rest_dispatch_table_collects_remaining_slots() {
    let label = "rd54_rest_dispatch";
    assert_eq!(
        node_prints(label, DISPATCH_TABLE_REST),
        "21",
        "{label}: node computes the two-argument call"
    );
    let rust = rust_of(DISPATCH_TABLE_REST);
    let main = format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\n\
         struct NoHost;\n\
         impl Host for NoHost {{}}\n\n\
         fn main() {{\n    \
         let host = NoHost;\n    \
         let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    \
         let entry = {label}::__TS_AOT_DISPATCH_TABLE\n        \
         .iter()\n        \
         .find(|(name, _)| *name == \"f\")\n        \
         .map(|(_, entry)| *entry)\n        \
         .expect(\"the dispatch table must carry `f`\");\n    \
         let none = entry(&ctx, &[1.0f64.to_bits()]);\n    \
         let three = entry(&ctx, &[1.0f64.to_bits(), 2.0f64.to_bits(), 3.0f64.to_bits()]);\n    \
         println!(\"{{}} {{}}\", f64::from_bits(none), f64::from_bits(three));\n\
         }}\n"
    );
    let stdout = run_generated_crate(label, &rust, &main);
    let printed = stdout.lines().last().unwrap_or_default().trim().to_owned();
    assert_eq!(
        printed, "1 21",
        "{label}: the dispatch wrapper must collect `_args[fixed..]` into the rest array (node \
         prints 1 for `f(1)` and 21 for `f(1, 2, 3)`); got `{printed}` with stdout:\n{stdout}"
    );
}

#[test]
fn rd54_unannotated_rest_parameter_is_refused() {
    let message = assert_refused_with(
        "rd54_rest_unannotated",
        "export function got(...rest): number { return rest.length; }\n",
        "E0405",
        "0",
    );
    assert!(
        message.contains("rest parameter `rest`") && message.contains("array"),
        "the refusal must name the rest parameter and require an array type; got {message}"
    );
}

#[test]
fn rd54_non_array_rest_annotation_is_refused() {
    let message = assert_refused_with(
        "rd54_rest_non_array",
        "export function got(...rest: number): number { return rest.length; }\n",
        "E0405",
        "0",
    );
    assert!(
        message.contains("array type"),
        "the refusal must require an array type; got {message}"
    );
}

#[test]
fn rd54_rest_annotation_that_is_any_array_is_refused() {
    let message = assert_refused_with(
        "rd54_rest_any_array",
        "function f(...rest: any[]): number { return rest.length; }\n\
         export function got(): number { return f(1, 2, 3); }\n",
        "E0401",
        "3",
    );
    assert!(
        message.contains("`any`"),
        "the refusal must name `any` as the unsupported element type; got {message}"
    );
}

#[test]
fn rd54_rest_in_generator_is_refused_for_the_array_parameter_reason() {
    let rest_message = assert_refused_with(
        "rd54_rest_generator",
        "export function got(): number { function* gen(a: number, ...rest: number[]): Generator<number> { yield a + rest.length; } let total = 0; for (const v of gen(1, 2, 3)) { total = total + v; } return total; }\n",
        "E0515",
        "3",
    );
    let plain_message = assert_refused_with(
        "rd54_rest_generator_plain",
        "export function got(): number { function* gen(a: number, rest: number[]): Generator<number> { yield a + rest.length; } let total = 0; for (const v of gen(1, [2, 3])) { total = total + v; } return total; }\n",
        "E0515",
        "3",
    );
    assert_eq!(
        rest_message, plain_message,
        "a generator that takes an array parameter is refused for the same reason whether the \
         array comes from a rest parameter or from a plain parameter"
    );
}

#[test]
fn rd54_rest_spread_into_a_non_variadic_call_is_refused() {
    let message = assert_refused_with(
        "rd54_rest_spread_refused",
        "function add(a: number, b: number): number { return a + b; }\n\
         export function got(): number { const values: number[] = [1, 2]; return add(...values); }\n",
        "E0500",
        "3",
    );
    assert!(
        message.contains("rest parameter"),
        "the refusal must explain that only a rest parameter can collect a spread; got {message}"
    );
}
