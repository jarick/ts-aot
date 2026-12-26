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
        "ts_aot_rd80_node_{}_{}",
        std::process::id(),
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
fn assert_refused(label: &str, source: &str, code: &str) {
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
}

fn accumulated_number() -> &'static str {
    "let n: i64 = 0; for (const v of gen(1.5)) { n = n + v; } "
}

fn integer_call_source(argument: &str) -> String {
    format!(
        "function* gen(x: number): Generator<number> {{ yield x; }}\n\
         function f(a: i64): number {{ return a; }}\n\
         export function got(): number {{ {}return f({argument}); }}\n",
        accumulated_number(),
    )
}

fn array_index_source(index: &str) -> String {
    format!(
        "function* gen(x: number): Generator<number> {{ yield x; }}\n\
         export function got(): number {{ {}const a = [10, 20, 30]; return a[{index}]; }}\n",
        accumulated_number(),
    )
}

fn dual_staticness_source(declarations: &str, call: &str) -> String {
    format!(
        "function* gen(x: number): Generator<number> {{ yield x; }}\n\
         class B {{ {declarations} }}\n\
         export function got(): number {{ {}return {call}; }}\n",
        accumulated_number(),
    )
}

fn inherited_source(declarations: &str, call: &str) -> String {
    format!(
        "function* gen(x: number): Generator<number> {{ yield x; }}\n\
         class Base {{ {declarations} }}\nclass Derived extends Base {{ }}\n\
         export function got(): number {{ {}return {call}; }}\n",
        accumulated_number(),
    )
}

fn single_method_source(declaration: &str, call: &str) -> String {
    format!(
        "function* gen(x: number): Generator<number> {{ yield x; }}\n\
         class B {{ {declaration} }}\n\
         export function got(): number {{ {}return {call}; }}\n",
        accumulated_number(),
    )
}

#[track_caller]
fn assert_instance_method_call(label: &str, rust: &str) {
    let flat = compact(rust);
    assert!(
        flat.contains("(self,") && flat.contains("a:f64)"),
        "{label}: the resolved instance method must keep the receiver and the `number` parameter; \
         got:\n{rust}"
    );
    assert!(
        !flat.contains("asi64)"),
        "{label}: the instance call must forward the widened place without an integer conversion; \
         got:\n{rust}"
    );
}

#[test]
fn an_instance_call_on_a_dual_staticness_class_reaches_the_instance_method() {
    for (label, declarations) in [
        (
            "rd80_instance_number_static_integer",
            "f(a: number): number { return a; } static f(a: i64): number { return a; }",
        ),
        (
            "rd80_static_integer_instance_number",
            "static f(a: i64): number { return a; } f(a: number): number { return a; }",
        ),
    ] {
        let source = dual_staticness_source(declarations, "new B().f(n)");
        let rust = assert_matches_node(label, &source, "1.5");
        assert_instance_method_call(label, &rust);
    }
    let inherited = inherited_source(
        "static f(a: i64): number { return a; } f(a: number): number { return a; }",
        "new Derived().f(n)",
    );
    let rust = assert_matches_node(
        "rd80_inherited_instance_number_beside_static_integer",
        &inherited,
        "1.5",
    );
    assert!(
        compact(&rust).contains("Derived__f_2(__tmp")
            || compact(&rust).contains("Derived__f(__tmp"),
        "the inherited instance method must be called through the receiver; got:\n{rust}"
    );
    let single = single_method_source("f(a: number): number { return a; }", "new B().f(n)");
    let rust = assert_matches_node("rd80_instance_only_number", &single, "1.5");
    assert_instance_method_call("rd80_instance_only_number", &rust);
}

#[test]
fn a_static_call_on_a_dual_staticness_class_reaches_the_static_method() {
    for (label, declarations) in [
        (
            "rd80_static_number_instance_integer",
            "static f(a: number): number { return a; } f(a: i64): number { return a; }",
        ),
        (
            "rd80_instance_integer_static_number",
            "f(a: i64): number { return a; } static f(a: number): number { return a; }",
        ),
    ] {
        let source = dual_staticness_source(declarations, "B.f(n)");
        let rust = assert_matches_node(label, &source, "1.5");
        let flat = compact(&rust);
        assert!(
            flat.contains("B__f_2(__ctx,n)") || flat.contains("B__f(__ctx,n)"),
            "{label}: the static call must reach the static method, which takes no receiver; \
             got:\n{rust}"
        );
        assert!(
            !flat.contains("asi64"),
            "{label}: the static method's `number` parameter must receive the widened place \
             unchanged; got:\n{rust}"
        );
    }
    let inherited = inherited_source("static f(a: number): number { return a; }", "Derived.f(n)");
    let rust = assert_matches_node("rd80_inherited_static_number", &inherited, "1.5");
    assert!(
        compact(&rust).contains("Derived__f(__ctx,n)"),
        "the inherited static method must be called without a receiver; got:\n{rust}"
    );
    let single = single_method_source("static f(a: number): number { return a; }", "B.f(n)");
    let rust = assert_matches_node("rd80_static_only_number", &single, "1.5");
    assert!(
        compact(&rust).contains("B__f(__ctx,n)"),
        "the static-only method must be called without a receiver; got:\n{rust}"
    );
}

#[test]
fn a_dual_staticness_class_refuses_an_integer_receiver() {
    for (label, source) in [
        (
            "rd80_instance_integer_static_number_instance_call",
            dual_staticness_source(
                "f(a: i64): number { return a; } static f(a: number): number { return a; }",
                "new B().f(n)",
            ),
        ),
        (
            "rd80_static_integer_instance_number_static_call",
            dual_staticness_source(
                "static f(a: i64): number { return a; } f(a: number): number { return a; }",
                "B.f(n)",
            ),
        ),
        (
            "rd80_instance_only_integer",
            single_method_source("f(a: i64): number { return a; }", "new B().f(n)"),
        ),
        (
            "rd80_static_only_integer",
            single_method_source("static f(a: i64): number { return a; }", "B.f(n)"),
        ),
        (
            "rd80_inherited_static_integer",
            inherited_source("static f(a: i64): number { return a; }", "Derived.f(n)"),
        ),
    ] {
        assert_eq!(
            node_prints(label, &source),
            "1.5",
            "{label}: node keeps the fractional accumulator, so the integer receiver would \
             truncate it"
        );
        assert_refused(label, &source, "E0518");
    }
}

#[test]
fn calls_whose_argument_is_a_zero_product_or_self_difference_are_refused() {
    for (label, argument) in [
        ("rd80_call_mul_zero", "n * 0"),
        ("rd80_call_self_sub", "n - n"),
    ] {
        let source = integer_call_source(argument);
        assert_eq!(
            node_prints(label, &source),
            "0",
            "{label}: node only reaches `0` for a finite accumulator; `NaN` and `Infinity` do not"
        );
        assert_refused(label, &source, "E0518");
    }
}

#[test]
fn array_indices_whose_index_is_a_zero_product_or_self_difference_are_refused() {
    for (label, index) in [
        ("rd80_index_mul_zero", "n * 0"),
        ("rd80_index_self_sub", "n - n"),
    ] {
        let source = array_index_source(index);
        assert_eq!(
            node_prints(label, &source),
            "10",
            "{label}: node only indexes slot 0 for a finite accumulator"
        );
        assert_refused(label, &source, "E0518");
    }
}

#[test]
fn calls_whose_argument_may_retain_a_fraction_are_still_refused() {
    for (label, argument) in [
        ("rd80_call_add_zero", "n + 0"),
        ("rd80_call_mul_one", "n * 1"),
    ] {
        let source = integer_call_source(argument);
        assert_eq!(
            node_prints(label, &source),
            "1.5",
            "{label}: node keeps the fractional accumulator"
        );
        assert_refused(label, &source, "E0518");
    }
}

#[test]
fn a_computed_index_that_may_retain_a_fraction_is_still_refused() {
    let source = array_index_source("n + 1");
    assert_eq!(
        node_prints("rd80_index_add_one", &source),
        "undefined",
        "node reads an absent slot for the fractional index `n + 1`, while the backend truncates \
         it through `as i64` and reads `a[2]`"
    );
    assert_refused("rd80_index_add_one", &source, "E0518");
}
