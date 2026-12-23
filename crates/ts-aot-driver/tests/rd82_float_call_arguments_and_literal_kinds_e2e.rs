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

fn node_prints(label: &str, source: &str) -> String {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_rd82_node_{}_{}_{}",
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

fn sync_main(package: &str) -> String {
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\nstruct NoHost;\nimpl Host for NoHost {{}}\n\n\
         fn main() {{\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    \
         println!(\"{{}}\", {package}::got(&ctx));\n}}\n"
    )
}

fn aot_prints(label: &str, source: &str) -> String {
    let out = compile(source);
    assert!(
        !out.has_errors(),
        "{label}: the source must compile through the full pipeline; got {:?}",
        out.diagnostics
    );
    let rust = out
        .rust_source
        .expect("emit-crate must populate rust_source");
    check_generated_crate(label, &rust);
    run_generated_crate(label, &rust, &sync_main(label))
        .trim()
        .to_owned()
}

#[track_caller]
fn assert_matches_node(label: &str, source: &str, expected: &str) -> String {
    let node = node_prints(label, source);
    assert_eq!(
        node, expected,
        "{label}: the node oracle must produce the fixture's documented value"
    );
    let stdout = aot_prints(label, source);
    assert_eq!(
        stdout, node,
        "{label}: the generated crate must print what node --experimental-strip-types prints"
    );
    stdout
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

fn integral_argument_source(argument: &str) -> String {
    format!(
        "function* gen(x: number): Generator<number> {{ yield x; }}\n\
         function g(): i64 {{ return 3; }}\n\
         function f(a: i64): number {{ return a; }}\n\
         export function got(): number {{ let n: i64 = 0; let y: i64 = 7; \
         for (const v of gen(1.5)) {{ n = n + v; }} return f({argument}); }}\n"
    )
}

const FLOAT_LITERAL_ARGUMENT: &str = "
function* gen(x: number): Generator<number> { yield x; }
function f(a: i64): number { return a; }
export function got(): number { let n: i64 = 0; for (const v of gen(1.5)) { n = n + v; } return f(2.5); }
";

const FLOAT_LOCAL_ARGUMENT: &str = "
function* gen(x: number): Generator<number> { yield x; }
function f(a: i64): number { return a; }
export function got(): number { let n: i64 = 0; let x: number = 2.5; for (const v of gen(1.5)) { n = n + v; } return f(x); }
";

const FLOAT_RETURNING_CALL_ARGUMENT: &str = "
function* gen(x: number): Generator<number> { yield x; }
function acc(): number { let m: i64 = 0; for (const v of gen(1.5)) { m = m + v; } return m; }
function f(a: i64): number { return a; }
export function got(): number { let n: i64 = 0; for (const v of gen(1.5)) { n = n + v; } return f(acc()); }
";

const NEGATED_WIDENED_PLACE_ARGUMENT: &str = "
function* gen(x: number): Generator<number> { yield x; }
function f(a: i64): number { return a; }
export function got(): number { let n: i64 = 0; for (const v of gen(1.5)) { n = n + v; } return f(-n); }
";

const INTEGER_ONLY_FLOAT_LITERAL_ARGUMENT: &str = "
function f(a: i64): i64 { return a; }
function* gen(x: number): Generator<number> { yield x; }
export function got(): i64 { let n: i64 = 0; for (const v of gen(1.5)) { n = n + v; } return f(2.5); }
";

const BITWISE_ARGUMENT_ASSERTED_TO_NUMBER: &str = "
function* gen(x: number): Generator<number> { yield x; }
function f(a: i64): number { return a; }
export function got(): number { let n: i64 = 0; for (const v of gen(1.5)) { n = n + v; } return f((n | 0) as number); }
";

const FLOAT_CALL_TO_FLOAT_PARAMETER: &str = "
function* gen(x: number): Generator<number> { yield x; }
function acc(): number { let m: i64 = 0; for (const v of gen(1.5)) { m = m + v; } return m; }
function h(a: number): number { return a; }
export function got(): number { let n: i64 = 0; for (const v of gen(1.5)) { n = n + v; } return h(acc()); }
";

const FLOAT_CALL_TO_NULLABLE_FLOAT_PARAMETER: &str = "
function* gen(x: number): Generator<number> { yield x; }
function acc(): number { let m: i64 = 0; for (const v of gen(1.5)) { m = m + v; } return m; }
function h(a: number | null): number { return a ?? -1; }
export function got(): number { let n: i64 = 0; for (const v of gen(1.5)) { n = n + v; } return h(acc()); }
";

const FLOAT_CALL_AT_RETURN_BOUNDARY: &str = "
function* gen(x: number): Generator<number> { yield x; }
function acc(): number { let m: i64 = 0; for (const v of gen(1.5)) { m = m + v; } return m; }
function keep(): i64 { let n: i64 = 0; for (const v of gen(1.5)) { n = n + v; } return acc(); }
export function got(): number { return keep(); }
";

const FLOAT_CALL_AT_LET_BOUNDARY: &str = "
function* gen(x: number): Generator<number> { yield x; }
function acc(): number { let m: i64 = 0; for (const v of gen(1.5)) { m = m + v; } return m; }
function keep(): i64 { let n: i64 = 0; for (const v of gen(1.5)) { n = n + v; } const z: i64 = acc(); return z; }
export function got(): number { return keep(); }
";

const FLOAT_CALL_AT_INDEX_BOUNDARY: &str = "
function* gen(x: number): Generator<number> { yield x; }
function acc(): number { let m: i64 = 0; for (const v of gen(1.5)) { m = m + v; } return m; }
function keep(): number { let n: i64 = 0; for (const v of gen(1.5)) { n = n + v; } const a = [10, 20, 30]; return a[acc()] ?? -1; }
export function got(): number { return keep(); }
";

#[test]
fn a_float_literal_call_argument_is_refused_where_a_widened_place_exists() {
    assert_eq!(
        node_prints("rd82_float_literal_node", FLOAT_LITERAL_ARGUMENT),
        "2.5",
        "node keeps the fractional literal argument"
    );
    assert_refused("rd82_float_literal", FLOAT_LITERAL_ARGUMENT, "E0518");
}

#[test]
fn a_float_local_call_argument_is_refused_where_a_widened_place_exists() {
    assert_eq!(
        node_prints("rd82_float_local_node", FLOAT_LOCAL_ARGUMENT),
        "2.5",
        "node keeps the fractional argument through the `number` local"
    );
    assert_refused("rd82_float_local", FLOAT_LOCAL_ARGUMENT, "E0518");
}

#[test]
fn a_float_returning_call_argument_is_refused_where_a_widened_place_exists() {
    assert_eq!(
        node_prints("rd82_float_call_node", FLOAT_RETURNING_CALL_ARGUMENT),
        "1.5",
        "node keeps the fractional accumulator across the inner call"
    );
    assert_refused(
        "rd82_float_returning_call",
        FLOAT_RETURNING_CALL_ARGUMENT,
        "E0518",
    );
}

#[test]
fn a_negated_widened_place_call_argument_is_refused() {
    assert_eq!(
        node_prints("rd82_negated_place_node", NEGATED_WIDENED_PLACE_ARGUMENT),
        "-1.5",
        "node keeps the negated fractional accumulator"
    );
    assert_refused(
        "rd82_negated_widened_place",
        NEGATED_WIDENED_PLACE_ARGUMENT,
        "E0518",
    );
}

#[test]
fn a_float_literal_call_argument_in_an_integer_only_program_with_a_widened_place_is_refused() {
    assert_eq!(
        node_prints(
            "rd82_integer_only_literal_node",
            INTEGER_ONLY_FLOAT_LITERAL_ARGUMENT
        ),
        "2.5",
        "node keeps the fractional literal argument even when the program never writes `number`"
    );
    assert_refused(
        "rd82_integer_only_float_literal",
        INTEGER_ONLY_FLOAT_LITERAL_ARGUMENT,
        "E0518",
    );
}

#[test]
fn absence_guard_call_arguments_that_are_integral_by_static_type_or_literal_are_accepted() {
    for (label, argument, expected) in [
        ("rd82_integer_literal_argument", "2", "2"),
        ("rd82_integer_local_argument", "y", "7"),
        ("rd82_integer_call_argument", "g()", "3"),
        ("rd82_bitwise_argument", "n | 0", "1"),
        ("rd82_unsigned_shift_argument", "n >>> 0", "1"),
        ("rd82_integer_sum_argument", "y + 1", "8"),
    ] {
        assert_matches_node(label, &integral_argument_source(argument), expected);
    }
}

#[test]
fn a_bitwise_result_asserted_to_number_is_accepted() {
    assert_matches_node(
        "rd82_bitwise_assertion",
        BITWISE_ARGUMENT_ASSERTED_TO_NUMBER,
        "1",
    );
}

#[test]
fn absence_guard_a_float_returning_call_argument_to_a_float_parameter_is_accepted() {
    assert_matches_node("rd82_float_parameter", FLOAT_CALL_TO_FLOAT_PARAMETER, "1.5");
}

#[test]
fn absence_guard_a_float_returning_call_argument_to_a_nullable_float_parameter_is_accepted() {
    assert_matches_node(
        "rd82_nullable_float_parameter",
        FLOAT_CALL_TO_NULLABLE_FLOAT_PARAMETER,
        "1.5",
    );
}

#[test]
fn absence_guard_float_returning_calls_outside_a_call_argument_keep_the_boundary_conversion() {
    for (label, source, node, converted) in [
        (
            "rd82_float_call_return_boundary",
            FLOAT_CALL_AT_RETURN_BOUNDARY,
            "1.5",
            "1",
        ),
        (
            "rd82_float_call_let_boundary",
            FLOAT_CALL_AT_LET_BOUNDARY,
            "1.5",
            "1",
        ),
    ] {
        assert_eq!(
            node_prints(label, source),
            node,
            "{label}: node keeps the fractional value at the integer boundary"
        );
        let out = compile(source);
        assert!(
            !out.has_errors(),
            "{label}: only a call argument is checked, so the integer boundary of a `return` or \
             `let` still accepts the float-valued call; got {:?}",
            out.diagnostics
        );
        let rust = out
            .rust_source
            .expect("emit-crate must populate rust_source");
        check_generated_crate(label, &rust);
        let output = run_generated_crate_output(label, &rust, &sync_main(label));
        assert!(
            output.status.success(),
            "{label}: the accepted source must build and run;\nstderr:\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&output.stdout).trim(),
            converted,
            "{label}: the integer boundary still converts the float-valued call through `as i64`, \
             printing {converted} where node prints {node}; this is the pre-existing conversion \
             this pass leaves in place outside a call argument"
        );
    }
    assert_matches_node(
        "rd82_float_call_index_boundary",
        FLOAT_CALL_AT_INDEX_BOUNDARY,
        "-1",
    );
}
