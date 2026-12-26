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

fn node_prints(label: &str, source: &str) -> String {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_rd86_node_{}_{}_{}",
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
fn assert_refused_with_node(label: &str, source: &str, node: &str, code: &str) {
    assert_eq!(
        node_prints(label, source),
        node,
        "{label}: the node oracle documents the value the refusal keeps out of the crate"
    );
    assert_refused(label, source, code);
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
fn the_float_spelling_of_i64_min_is_accepted_like_the_integer_spelling() {
    for (label, literal) in [
        ("rd86_negative_i64_min_float", "-9223372036854775808.0"),
        ("rd86_negative_i64_min_integer", "-9223372036854775808"),
        ("rd86_negative_i64_min_hex", "-0x8000000000000000"),
    ] {
        let rust = assert_matches_node(
            label,
            &program("", &format!("let x: number = {literal}; return f(x);")),
            "-9223372036854776000",
        );
        assert!(
            compact(&rust).contains("asi64"),
            "{label}: the widened place must still convert through `as i64`; got:\n{rust}"
        );
    }
    let float = emitted(
        "rd86_negative_i64_min_float_constant",
        &program("", "let x: number = -9223372036854775808.0; return f(x);"),
    );
    assert!(
        compact(&float).contains("-(9223372036854776000.0)"),
        "the float spelling must stay an f64 literal; got:\n{float}"
    );
}

#[test]
fn a_decimal_literal_that_rounds_onto_i64_min_is_bit_identical_to_the_in_range_spelling() {
    let in_range = emitted(
        "rd86_i64_min_float_exact",
        &program("", "let x: number = -9223372036854775808.0; return f(x);"),
    );
    let rounded = emitted(
        "rd86_i64_min_float_rounded",
        &program("", "let x: number = -9223372036854775809.0; return f(x);"),
    );
    assert_eq!(
        compact(&rounded),
        compact(&in_range),
        "the two decimal spellings reach the HIR as the same f64, so they cannot be told apart"
    );
    assert_matches_node(
        "rd86_i64_min_float_rounded_run",
        &program("", "let x: number = -9223372036854775809.0; return f(x);"),
        "-9223372036854776000",
    );
}

#[test]
fn the_float_boundary_above_i64_min_stays_refused() {
    for (label, literal, node) in [
        (
            "rd86_negative_i64_min_minus_one_integer",
            "-9223372036854775809",
            "-9223372036854776000",
        ),
        ("rd86_negative_beyond_f64", "-1e19", "-10000000000000000000"),
        ("rd86_negative_fractional", "-2.5", "-2.5"),
    ] {
        assert_refused_with_node(
            label,
            &program("", &format!("let x: number = {literal}; return f(x);")),
            node,
            "E0518",
        );
    }
}

#[test]
fn an_integral_assignment_keeps_a_number_local_provably_integral() {
    for (label, body, node) in [
        (
            "rd86_assign_integral",
            "let x: number = 5; x = 6; return f(x);",
            "6",
        ),
        (
            "rd86_assign_integral_negated",
            "let x: number = 5; x = 6; return f(-x);",
            "-6",
        ),
        (
            "rd86_compound_add_integral",
            "let x: number = 5; x += 1; return f(x);",
            "6",
        ),
        (
            "rd86_compound_sub_integral",
            "let x: number = 5; x -= 1; return f(x);",
            "4",
        ),
        (
            "rd86_compound_mul_integral",
            "let x: number = 5; x *= 2; return f(x);",
            "10",
        ),
        (
            "rd86_assign_integral_from_integral_local",
            "let y: number = 5; let x: number = y; x = y; return f(x);",
            "5",
        ),
    ] {
        assert_matches_node(label, &program("", body), node);
    }
}

#[test]
fn an_integral_assignment_nested_in_a_statement_keeps_integrality() {
    for (label, body, node) in [
        (
            "rd86_assign_if",
            "let x: number = 5; if (n > 1) { x = 6; } return f(x);",
            "6",
        ),
        (
            "rd86_assign_switch",
            "let x: number = 5; switch (1) { case 1: x = 6; break; default: x = 7; } return f(x);",
            "6",
        ),
        (
            "rd86_assign_loop",
            "let x: number = 5; for (let i = 0; i < 2; i++) { x = 6; } return f(x);",
            "6",
        ),
        (
            "rd86_assign_closure",
            "let x: number = 5; const g = () => { x = 6; }; g(); return f(x);",
            "6",
        ),
        (
            "rd86_assign_catch",
            "let x: number = 5; try { throw 1; } catch (e) { x = 6; } return f(x);",
            "6",
        ),
    ] {
        assert_matches_node(label, &program("", body), node);
    }
}

#[test]
fn a_fractional_write_disqualifies_a_number_local() {
    for (label, body, node) in [
        (
            "rd86_assign_fractional",
            "let x: number = 5; x = 2.5; return f(x);",
            "2.5",
        ),
        (
            "rd86_compound_add_fractional",
            "let x: number = 5; x += 0.5; return f(x);",
            "5.5",
        ),
        (
            "rd86_compound_div_fractional",
            "let x: number = 5; x /= 2; return f(x);",
            "2.5",
        ),
        (
            "rd86_conditional_fractional_branch",
            "let x: number = 5; x = n > 1 ? 6 : 2.5; return f(x);",
            "6",
        ),
        (
            "rd86_assign_if_fractional",
            "let x: number = 5; if (n > 1) { x = 2.5; } return f(x);",
            "2.5",
        ),
        (
            "rd86_assign_switch_fractional",
            "let x: number = 5; switch (1) { case 1: x = 2.5; break; default: x = 7; } return f(x);",
            "2.5",
        ),
        (
            "rd86_assign_loop_fractional",
            "let x: number = 5; for (let i = 0; i < 2; i++) { x = 2.5; } return f(x);",
            "2.5",
        ),
        (
            "rd86_assign_closure_fractional",
            "let x: number = 5; const g = () => { x = 2.5; }; g(); return f(x);",
            "2.5",
        ),
        (
            "rd86_assign_catch_fractional",
            "let x: number = 5; try { throw 1; } catch (e) { x = 2.5; } return f(x);",
            "2.5",
        ),
        (
            "rd86_assign_uninitialized",
            "let x: number; x = 6; return f(x);",
            "6",
        ),
    ] {
        assert_refused_with_node(label, &program("", body), node, "E0518");
    }
}

#[test]
fn a_const_or_a_shadowed_name_keeps_its_own_writes() {
    for (label, body, node) in [
        (
            "rd86_const_integral",
            "const x: number = 5; return f(x);",
            "5",
        ),
        (
            "rd86_shadow_integral",
            "let x: number = 5; { let x: number = 7; x = 8; return f(x); }",
            "8",
        ),
        (
            "rd86_shadow_outer_unaffected",
            "let x: number = 5; x = 6; { let x: number = 2.5; } return f(x);",
            "6",
        ),
    ] {
        assert_matches_node(label, &program("", body), node);
    }
    for (label, body, node) in [
        (
            "rd86_const_fractional",
            "const x: number = 2.5; return f(x);",
            "2.5",
        ),
        (
            "rd86_shadow_fractional",
            "let x: number = 5; x = 6; { let x: number = 2.5; return f(x); }",
            "2.5",
        ),
    ] {
        assert_refused_with_node(label, &program("", body), node, "E0518");
    }
}

const FIRST_TYPES: [(&str, &str); 6] = [
    (
        "string",
        "export function nameOf(): string { return \"x\"; }",
    ),
    ("null", "type A = null;"),
    ("void", "type A = void;"),
    ("boolean", "type A = boolean;"),
    ("number", "type A = number;"),
    ("class", "class C { v: number = 0; }"),
];

fn generic_program(prefix: &str, body: &str) -> String {
    format!(
        "{prefix}\nfunction id<T>(x: T): T {{ return x; }}\nexport function got(): number {{ {body} }}\n"
    )
}

#[test]
fn a_nullish_coalesce_argument_infers_the_right_hand_type() {
    for (name, prefix) in FIRST_TYPES {
        for (case, body, node) in [
            ("undefined_integer", "return id(undefined ?? 5);", "5"),
            ("null_integer", "return id(null ?? 5);", "5"),
            ("present_integer", "return id(5 ?? 6);", "5"),
            (
                "undefined_fractional",
                "return id(undefined ?? 2.5);",
                "2.5",
            ),
        ] {
            assert_matches_node(
                &format!("rd86_coalesce_argument_{case}_{name}"),
                &generic_program(prefix, body),
                node,
            );
        }
    }
}

#[test]
fn a_nullish_coalesce_argument_is_monomorphized_to_the_right_hand_type() {
    for (name, prefix) in FIRST_TYPES {
        let rust = emitted(
            &format!("rd86_coalesce_argument_integer_{name}"),
            &generic_program(prefix, "return id(undefined ?? 5);"),
        );
        assert!(
            compact(&rust).contains(":i64)"),
            "the literal branch must drive an integer monomorphization; got:\n{rust}"
        );
        let rust = emitted(
            &format!("rd86_coalesce_argument_fractional_{name}"),
            &generic_program(prefix, "return id(undefined ?? 2.5);"),
        );
        assert!(
            compact(&rust).contains(":f64)"),
            "the literal branch must drive a float monomorphization; got:\n{rust}"
        );
    }
}

#[test]
fn a_direct_nullish_coalesce_keeps_the_right_hand_type() {
    for (name, prefix) in FIRST_TYPES {
        for (case, body, node) in [
            ("undefined", "let z = undefined ?? 5; return z;", "5"),
            ("null", "let z = null ?? 5; return z;", "5"),
            (
                "undefined_fractional",
                "let z = undefined ?? 2.5; return z;",
                "2.5",
            ),
            ("present", "let z = 5 ?? 6; return z;", "5"),
        ] {
            assert_matches_node(
                &format!("rd86_direct_coalesce_{case}_{name}"),
                &generic_program(prefix, body),
                node,
            );
        }
    }
}
