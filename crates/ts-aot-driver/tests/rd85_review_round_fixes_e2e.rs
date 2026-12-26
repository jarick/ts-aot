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
        "ts_aot_rd85_node_{}_{}_{}",
        std::process::id(),
        label,
        counter
    ));
    std::fs::create_dir_all(&dir).expect("create the node fixture directory");
    let _directory = NodeFixtureDirectory(dir.clone());
    let file = dir.join("fixture.ts");
    let suffix = if source.contains("async function got") {
        "got().then((v) => console.log(String(v)));"
    } else {
        "console.log(String(got()));"
    };
    std::fs::write(&file, format!("{source}\n{suffix}\n")).expect("write the node fixture");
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

fn compact(rust: &str) -> String {
    rust.chars().filter(|c| !c.is_whitespace()).collect()
}

fn emitted(label: &str, source: &str) -> String {
    let out = compile(source);
    assert!(
        !out.has_errors(),
        "{label}: the source must compile through the full pipeline; got {:?}",
        out.diagnostics
    );
    out.rust_source
        .expect("emit-crate must populate rust_source")
}

#[track_caller]
fn assert_matches_node(label: &str, source: &str, expected: &str) -> String {
    let node = node_prints(label, source);
    assert_eq!(
        node, expected,
        "{label}: the node oracle must produce the fixture's documented value"
    );
    let rust = emitted(label, source);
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

#[track_caller]
fn generated_stdout(label: &str, source: &str) -> String {
    let rust = emitted(label, source);
    check_generated_crate(label, &rust);
    let output = run_generated_crate_output(label, &rust, &sync_main(label));
    assert!(
        output.status.success(),
        "{label}: the accepted source must build and run;\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

const PROGRAM_TEMPLATE: &str = "
function* gen(x: number): Generator<number> { yield x; }
function f(a: i64): number { return a; }
DECLARATIONS
export function got(): number { let n: i64 = 0; for (const v of gen(1.5)) { n = n + v; } BODY }
";

fn program(declarations: &str, body: &str) -> String {
    PROGRAM_TEMPLATE
        .replace("DECLARATIONS", declarations)
        .replace("BODY", body)
}

#[test]
fn a_negative_integral_literal_argument_is_provably_integral() {
    for (label, body, expected) in [
        (
            "rd85_negative_literal_local",
            "let x: number = -5; return f(x);",
            "-5",
        ),
        ("rd85_negative_literal_direct", "return f(-5);", "-5"),
        (
            "rd85_negated_integral_local",
            "let x: number = 5; return f(-x);",
            "-5",
        ),
    ] {
        assert_matches_node(label, &program("", body), expected);
    }
    let negative_zero = program("", "let x: number = -0; return f(x);");
    assert_eq!(
        node_prints("rd85_negative_zero_node", &negative_zero),
        "0",
        "node prints the zero value of the negative zero"
    );
    assert_refused("rd85_negative_zero", &negative_zero, "E0518");
    let rust = assert_matches_node(
        "rd85_asserted_negative_literal",
        &program("", "let y: number = (-5 as number); return f(y);"),
        "-5",
    );
    assert!(
        compact(&rust).contains("y:f64=-(5.0)"),
        "the asserted `number` local keeps the f64 width and converts through `as i64`; got:\n{rust}"
    );
}

#[test]
fn a_negative_literal_through_an_alias_is_accepted() {
    let source = program("type A = number;", "let x: A = -5; return f(x);");
    assert_eq!(
        node_prints("rd85_negative_alias_node", &source),
        "-5",
        "node keeps the aliased negative literal"
    );
    let stdout = generated_stdout("rd85_negative_alias", &source);
    assert_eq!(
        stdout, "-5",
        "an aliased negative literal must still reach the integer parameter with node's value"
    );
}

#[test]
fn an_in_range_negative_wide_literal_argument_matches_node() {
    for (label, literal) in [
        ("rd85_negative_i64_max", "-9223372036854775807"),
        ("rd85_negative_i64_min", "-9223372036854775808"),
    ] {
        assert_matches_node(
            label,
            &program("", &format!("let x: number = {literal}; return f(x);")),
            "-9223372036854776000",
        );
    }
}

#[test]
fn an_out_of_range_negative_literal_argument_is_refused_fail_closed() {
    let literal = "-9223372036854775809";
    let source = program("", &format!("let x: number = {literal}; return f(x);"));
    assert_eq!(
        node_prints("rd85_negative_i64_min_minus_one_node", &source),
        "-9223372036854776000",
        "node rounds the literal through `f64`, so the value alone cannot decide the write"
    );
    assert_refused("rd85_negative_i64_min_minus_one", &source, "E0518");
}

#[test]
fn the_positive_integer_literal_boundaries_keep_their_decisions() {
    for (label, literal, expected) in [
        (
            "rd85_positive_i64_max",
            "9223372036854775807",
            "9223372036854776000",
        ),
        (
            "rd85_positive_hex_i64_max",
            "0x7FFFFFFFFFFFFFFF",
            "9223372036854776000",
        ),
        (
            "rd85_positive_two_to_the_62",
            "4611686018427387904",
            "4611686018427388000",
        ),
    ] {
        assert_matches_node(
            label,
            &program("", &format!("let x: number = {literal}; return f(x);")),
            expected,
        );
    }
    for (label, body, node, code) in [
        (
            "rd85_positive_two_to_the_63",
            "let x: number = 9223372036854775808; return f(x);",
            "9223372036854776000",
            "E0518",
        ),
        (
            "rd85_positive_hex_two_to_the_63",
            "let x: number = 0x8000000000000000; return f(x);",
            "9223372036854776000",
            "E0518",
        ),
        (
            "rd85_positive_hex_u64_max",
            "let x: number = 0xFFFFFFFFFFFFFFFF; return f(x);",
            "18446744073709552000",
            "E0518",
        ),
        (
            "rd85_fractional_product",
            "let x: number = 2*1.5; return f(x);",
            "3",
            "E0518",
        ),
    ] {
        let source = program("", body);
        assert_eq!(
            node_prints(label, &source),
            node,
            "{label}: the node oracle documents the value the refusal keeps out of the crate"
        );
        assert_refused(label, &source, code);
    }
}

#[test]
fn an_inherited_constructor_argument_is_checked_like_the_declaring_constructor() {
    let declaring = "class B { a: i64 = 0; constructor(x: i64) { this.a = x; } }";
    let inherited =
        "class B { a: i64 = 0; constructor(x: i64) { this.a = x; } }\nclass D extends B { }";
    let two_level = "class B { a: i64 = 0; constructor(x: i64) { this.a = x; } }\nclass M extends B { }\nclass D extends M { }";
    let several = "class B { a: i64 = 0; b: i64 = 0; constructor(x: i64, y: i64) { this.a = x; this.b = y; } }\nclass D extends B { }";
    assert_matches_node(
        "rd85_inherited_integral_argument",
        &program(inherited, "const c = new D(2); return c.a;"),
        "2",
    );
    assert_refused(
        "rd85_declaring_fractional_argument",
        &program(declaring, "const c = new B(2.5); return c.a;"),
        "E0518",
    );
    assert_refused(
        "rd85_inherited_fractional_argument",
        &program(inherited, "const c = new D(2.5); return c.a;"),
        "E0518",
    );
    assert_refused(
        "rd85_two_level_inherited_fractional_argument",
        &program(two_level, "const c = new D(2.5); return c.a;"),
        "E0518",
    );
    assert_refused(
        "rd85_inherited_second_argument",
        &program(several, "const c = new D(2, 2.5); return c.a + c.b;"),
        "E0518",
    );
}

#[test]
fn a_subclass_constructor_wins_over_the_inherited_one() {
    let declarations = "class B { a: f64 = 0; constructor(x: i64) { this.a = x; } }\n\
                        class D extends B { constructor(y: f64) { super(0); this.a = y; } }";
    assert_matches_node(
        "rd85_subclass_constructor_wins",
        &program(declarations, "const c = new D(2.5); return c.a;"),
        "2.5",
    );
}

#[test]
fn a_rest_parameter_argument_is_checked_against_its_element_type() {
    assert_matches_node(
        "rd85_rest_integral_arguments",
        &program(
            "function g(...xs: i64[]): number { return xs[0]; }",
            "return g(2, 3);",
        ),
        "2",
    );
    assert_matches_node(
        "rd85_rest_after_fixed_integral_arguments",
        &program(
            "function g(a: i64, ...xs: i64[]): number { return a + xs[0]; }",
            "return g(1, 2);",
        ),
        "3",
    );
    assert_matches_node(
        "rd85_rest_without_arguments",
        &program(
            "function g(...xs: i64[]): number { return xs.length; }",
            "return g();",
        ),
        "0",
    );
    assert_matches_node(
        "rd85_rest_constructor_integral_argument",
        &program(
            "class C { a: i64 = 0; constructor(...xs: i64[]) { this.a = xs[0]; } }",
            "const c = new C(2); return c.a;",
        ),
        "2",
    );
    assert_refused(
        "rd85_rest_fractional_argument",
        &program(
            "function g(...xs: i64[]): number { return xs[0]; }",
            "return g(2.5);",
        ),
        "E0518",
    );
    assert_refused(
        "rd85_rest_after_fixed_fractional_argument",
        &program(
            "function g(a: i64, ...xs: i64[]): number { return a + xs[0]; }",
            "return g(1, 2.5);",
        ),
        "E0518",
    );
    assert_refused(
        "rd85_rest_constructor_fractional_argument",
        &program(
            "class C { a: i64 = 0; constructor(...xs: i64[]) { this.a = xs[0]; } }",
            "const c = new C(2.5); return c.a;",
        ),
        "E0518",
    );
    assert_refused(
        "rd85_rest_fractional_spread",
        &program(
            "function g(...xs: i64[]): number { return xs[0]; }",
            "return g(...[2.5]);",
        ),
        "E0518",
    );
}

const ASSERTION_PREFIXES: [(&str, &str); 5] = [
    (
        "string",
        "export function nameOf(): string { return \"x\"; }",
    ),
    ("null", "type A = null;"),
    ("void", "type A = void;"),
    ("boolean", "type A = boolean;"),
    ("number", "type A = number;"),
];

fn assertion_program(prefix: &str, body: &str) -> String {
    format!("{prefix}\nexport function got(): number {{ {body} }}\n")
}

#[test]
fn a_non_null_assertion_on_a_literal_takes_the_literal_type() {
    for (name, prefix) in ASSERTION_PREFIXES {
        let source = assertion_program(prefix, "let z = 0; z = 5!; return z;");
        let rust = emitted(&format!("rd85_assertion_integer_literal_{name}"), &source);
        assert!(
            compact(&rust).contains("z:i64=0"),
            "an integer literal assertion must not inherit a foreign first-interned type; got:\n{rust}"
        );
    }
    for (name, prefix) in [
        ("string", ASSERTION_PREFIXES[0].1),
        ("number", ASSERTION_PREFIXES[4].1),
    ] {
        assert_matches_node(
            &format!("rd85_assertion_integer_literal_{name}_value"),
            &assertion_program(prefix, "let z = 0; z = 5!; return z;"),
            "5",
        );
        assert_matches_node(
            &format!("rd85_assertion_float_literal_{name}_value"),
            &assertion_program(prefix, "let z = 0; z = 2.5!; return z;"),
            "2.5",
        );
    }
    assert_matches_node(
        "rd85_assertion_real_local",
        &assertion_program(
            ASSERTION_PREFIXES[0].1,
            "let t: number = 5; let z = 0; z = t!; return z;",
        ),
        "5",
    );
}

#[test]
fn a_non_null_assertion_keeps_the_refusals_that_do_not_depend_on_the_first_type() {
    for (name, prefix) in ASSERTION_PREFIXES {
        for (body, code) in [
            ("let z = 0; z = \"ab\"!; return z;", "E0408"),
            ("let z = 0; z = true!; return z;", "E0410"),
            ("let z = 0; z = null!; return z;", "P0018"),
            ("let z = 0; z = undefined!; return z;", "P0018"),
        ] {
            assert_refused(
                &format!("rd85_assertion_{name}"),
                &assertion_program(prefix, body),
                code,
            );
        }
    }
}

#[test]
fn an_awaited_integral_argument_documents_the_remaining_over_refusal() {
    const SOURCE: &str = "
function* gen(x: number): Generator<number> { yield x; }
async function acc(): Promise<number> { return 2; }
function f(a: i64): number { return a; }
export async function got(): Promise<number> { let n: i64 = 0; for (const v of gen(1.5)) { n = n + v; } return f(await acc()); }
";
    assert_eq!(
        node_prints("rd85_await_integral_node", SOURCE),
        "2",
        "node keeps the integral awaited value; the pass has no static promise result for an \
         `await` operand, so this refusal is conservative and stays a documented divergence"
    );
    assert_refused("rd85_await_integral", SOURCE, "E0518");
}
