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

fn normalized(rust: &str) -> String {
    rust.chars().filter(|c| !c.is_whitespace()).collect()
}

fn node_prints(label: &str, source: &str) -> String {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_rd52_numeric_{}_{}_{}",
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

fn main_that_prints(package: &str) -> String {
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\nstruct NoHost;\nimpl Host for NoHost {{}}\n\n\
         fn main() {{\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    \
         println!(\"{{}}\", {package}::got(&ctx));\n}}\n"
    )
}

#[track_caller]
fn assert_matches_node(label: &str, package: &str, source: &str, rust_needles: &[&str]) {
    let expected = node_prints(label, source);
    let rust = rust_of(source);
    let flat = normalized(&rust);
    for needle in rust_needles {
        assert!(
            flat.contains(needle),
            "{label}: the emitted Rust must contain {needle:?}; got:\n{rust}"
        );
    }
    let stdout = run_generated_crate(package, &rust, &main_that_prints(package));
    assert_eq!(
        stdout.trim(),
        expected,
        "{label}: the generated crate must print what node --experimental-strip-types prints"
    );
}

const FOR_LOOP_SOURCE: &str = "
export function got(): number { let s = 0; for (let i = 0; i < 3; i = i + 1) { s = s + 0.1; } return s; }
";

const DIRECT_SOURCE: &str = "
export function got(): number { let s = 0; s = s + 0.5; return s; }
";

const COMPOUND_SOURCE: &str = "
export function got(): number { let s = 0; s += 0.1; return s; }
";

const WHILE_SOURCE: &str = "
export function got(): number { let s = 0; let i = 0; while (i < 3) { s = s + 0.1; i = i + 1; } return s; }
";

const NESTED_SOURCE: &str = "
export function got(): number { let s = 0; for (let i = 0; i < 2; i = i + 1) { for (let j = 0; j < 2; j = j + 1) { s = s + 0.25; } } return s; }
";

const PARAMETER_SOURCE: &str = "
function takeInt(s: i64): number { s = s + 0.1; return s; }
export function got(): number { return takeInt(0); }
";

const FIELD_SOURCE: &str = "
class Acc { s = 0; add(): number { this.s = this.s + 0.25; return this.s; } }
export function got(): number { const a = new Acc(); a.add(); a.add(); return a.add(); }
";

const CALL_SOURCE: &str = "
function zero(): i64 { return 0; }
export function got(): number { let s = zero(); s = s + 0.1; return s; }
";

const ASSIGN_CALL_SOURCE: &str = "
function half(): number { return 0.5; }
export function got(): number { let s = 0; s = half(); return s; }
";

const MULTIPLY_SOURCE: &str = "
export function got(): number { let s = 1; s = s * 2.5; return s; }
";

const INTEGER_SOURCE: &str = "
export function got(): number { let s = 0; s = s + 1; s = s + 1; return s; }
";

#[test]
fn a_for_loop_accumulator_initialized_from_an_integer_literal_stays_a_double() {
    assert_matches_node(
        "rd52_for",
        "rd52_for",
        FOR_LOOP_SOURCE,
        &[
            "pubfngot<'a>(__ctx:&ts_aot_runtime::Ctx<'a>,)->f64",
            "s:f64=0.0;",
        ],
    );
}

#[test]
fn a_direct_assignment_accumulator_stays_a_double() {
    assert_matches_node(
        "rd52_direct",
        "rd52_direct",
        DIRECT_SOURCE,
        &["s:f64=0.0;", "=s+0.5;"],
    );
}

#[test]
fn a_compound_assignment_accumulator_stays_a_double() {
    assert_matches_node(
        "rd52_compnd",
        "rd52_compnd",
        COMPOUND_SOURCE,
        &["s:f64=0.0;", "+0.1;"],
    );
}

#[test]
fn a_while_loop_accumulator_stays_a_double() {
    assert_matches_node("rd52_while", "rd52_while", WHILE_SOURCE, &["s:f64=0.0;"]);
}

#[test]
fn a_nested_loop_accumulator_stays_a_double() {
    assert_matches_node("rd52_nested", "rd52_nested", NESTED_SOURCE, &["s:f64=0.0;"]);
}

#[test]
fn an_integer_parameter_accumulated_with_a_float_keeps_its_declared_type() {
    let rust = rust_of(PARAMETER_SOURCE);
    let flat = normalized(&rust);
    assert!(
        flat.contains("fntakeInt<'a>(__ctx:&ts_aot_runtime::Ctx<'a>,muts:i64)->f64"),
        "`takeInt` declares `s: i64`, so the widening pass must keep the declared Rust type and \
         the emitted signature; got:\n{rust}"
    );
    assert!(
        flat.contains(")+0.1)asi64"),
        "writing a computed float into the declared `i64` place keeps the existing dialect \
         narrowing, spelled with an explicit `as i64`; got:\n{rust}"
    );
    assert!(
        flat.contains("lets:i64=__slot_0asi64;"),
        "the dispatch entry of an annotated parameter must read the declared `i64`; got:\n{rust}"
    );
    assert!(
        flat.contains("returntakeInt(__ctx,0);"),
        "the call site of an annotated parameter must pass the declared `i64`; got:\n{rust}"
    );
    let expected = node_prints("rd52_param", PARAMETER_SOURCE);
    assert_eq!(
        expected, "0.1",
        "node --experimental-strip-types evaluates `takeInt(0)` to 0.1"
    );
    let stdout = run_generated_crate("rd52_param", &rust, &main_that_prints("rd52_param"));
    assert_eq!(
        stdout.trim(),
        "0",
        "the declared `i64` narrows 0.1 to 0, and the compiler must not fake node's 0.1 by \
         widening an explicitly annotated parameter"
    );
}

#[test]
fn a_class_field_accumulator_becomes_a_double() {
    assert_matches_node(
        "rd52_field",
        "rd52_field",
        FIELD_SOURCE,
        &["pubs:::std::rc::Rc<::core::cell::RefCell<f64>>"],
    );
}

#[test]
fn an_accumulator_initialized_from_a_call_becomes_a_double() {
    assert_matches_node(
        "rd52_call",
        "rd52_call",
        CALL_SOURCE,
        &["s:f64=((zero(__ctx))asf64);"],
    );
}

#[test]
fn an_accumulator_assigned_from_a_float_call_becomes_a_double() {
    assert_matches_node(
        "rd52_acall",
        "rd52_acall",
        ASSIGN_CALL_SOURCE,
        &["s:f64=0.0;", "=half(__ctx);"],
    );
}

#[test]
fn a_multiplied_accumulator_stays_a_double() {
    assert_matches_node(
        "rd52_mul",
        "rd52_mul",
        MULTIPLY_SOURCE,
        &["s:f64=1.0;", "=s*2.5;"],
    );
}

#[test]
fn a_genuinely_integer_accumulator_stays_an_integer() {
    let rust = rust_of(INTEGER_SOURCE);
    let flat = normalized(&rust);
    assert!(
        flat.contains("s:i64=0;"),
        "an accumulator that only ever adds integers must stay `i64`, so no `i64`-to-`f64` churn \
         is introduced; got:\n{rust}"
    );
    let expected = node_prints("rd52_int", INTEGER_SOURCE);
    assert_eq!(expected, "2");
    let stdout = run_generated_crate("rd52_int", &rust, &main_that_prints("rd52_int"));
    assert_eq!(
        stdout.trim(),
        expected,
        "the integer accumulator must print 2"
    );
}
