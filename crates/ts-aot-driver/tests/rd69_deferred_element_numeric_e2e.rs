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
        "the source must compile through the full pipeline; got {:?}",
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
        "ts_aot_rd69_deferred_element_{}_{}_{}",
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

const GENERIC_IDENTITY_SOURCE: &str = "
function id<T>(v: T): T { return v; }
export function got(): number {
    const xs: number[] | undefined = [1.5, 2.5];
    let n = 0;
    for (const x of id(xs)) { n = n + x; }
    return n;
}
";

const GENERIC_BODY_SOURCE: &str = "
function each<T>(xs: T): number { let n = 0; for (const x of xs) { n = n + x; } return n; }
export function got(): number {
    const xs: number[] | undefined = [1.5, 2.5];
    return each(xs);
}
";

const ANNOTATED_ACCUMULATOR_SOURCE: &str = "
function id<T>(v: T): T { return v; }
export function got(): number {
    const xs: number[] | undefined = [1.5, 2.5];
    let n: number = 0;
    for (const x of id(xs)) { n = n + x; }
    return n;
}
";

const INTEGER_ARRAY_SOURCE: &str = "
export function got(): number { let n = 0; for (const x of [1, 2, 3]) { n += x; } return n; }
";

const ANNOTATED_INTEGER_ARRAY_SOURCE: &str = "
export function got(): number {
    const xs: i64[] = [1, 2, 3];
    let total = 0;
    for (const n of xs) { total = total + n; }
    return total;
}
";

const GENERATOR_SOURCE: &str = "
function* g(): Generator<number> { yield 1; yield 2; }
export function got(): number { const it = g(); let s = 0; for (const v of it) { s = s + v; } return s; }
";

const GENERIC_INTEGER_GENERATOR_SOURCE: &str = "
function* gen<T>(x: T): Generator<T> { yield x; }
export function got(): number { let s = 0; for (const v of gen(5)) { s = s + v; } return s; }
";

const GENERIC_FLOAT_GENERATOR_SOURCE: &str = "
function* gen<T>(x: T): Generator<T> { yield x; yield x; }
export function got(): number { let s = 0; for (const v of gen(1.5)) { s = s + v; } return s; }
";

#[test]
fn an_unannotated_accumulator_over_a_generic_iterand_keeps_the_fraction() {
    assert_matches_node(
        "rd69_id",
        "rd69_id",
        GENERIC_IDENTITY_SOURCE,
        &[
            "pubfngot<'a>(__ctx:&ts_aot_runtime::Ctx<'a>,)->f64",
            "letmutn:f64=0.0;",
            "n+__for_of_",
        ],
    );
}

#[test]
fn an_unannotated_accumulator_inside_a_generic_body_keeps_the_fraction() {
    assert_matches_node(
        "rd69_each",
        "rd69_each",
        GENERIC_BODY_SOURCE,
        &["letmutn:f64=0.0;", "n+__for_of_"],
    );
}

#[test]
fn an_unannotated_accumulator_over_a_float_generator_keeps_the_fraction() {
    assert_matches_node(
        "rd69_gen",
        "rd69_gen",
        GENERATOR_SOURCE,
        &["letmuts:f64=0.0;"],
    );
}

#[test]
fn an_unannotated_accumulator_over_a_generic_generator_keeps_the_instantiated_type() {
    assert_matches_node(
        "rd69_ggen",
        "rd69_ggen",
        GENERIC_INTEGER_GENERATOR_SOURCE,
        &["letmuts:i64=0;"],
    );
    assert_matches_node(
        "rd69_fgen",
        "rd69_fgen",
        GENERIC_FLOAT_GENERATOR_SOURCE,
        &["letmuts:f64=0.0;"],
    );
}

#[test]
fn an_annotated_accumulator_still_keeps_the_fraction() {
    assert_matches_node(
        "rd69_annotated",
        "rd69_annotated",
        ANNOTATED_ACCUMULATOR_SOURCE,
        &["letmutn:f64=0.0;"],
    );
}

#[test]
fn a_literal_integer_array_accumulator_still_sums_to_an_integer_value() {
    assert_matches_node(
        "rd69_ints",
        "rd69_ints",
        INTEGER_ARRAY_SOURCE,
        &["letmutn:f64=0.0;"],
    );
}

#[test]
fn a_declared_integer_array_accumulator_stays_an_integer() {
    let rust = rust_of(ANNOTATED_INTEGER_ARRAY_SOURCE);
    let flat = normalized(&rust);
    assert!(
        flat.contains("letmuttotal:i64=0;"),
        "`const xs: i64[] = [1, 2, 3]` has a resolved integer element type, so the accumulator \
         must stay `i64`; got:\n{rust}"
    );
    let expected = node_prints("rd69_declared", ANNOTATED_INTEGER_ARRAY_SOURCE);
    assert_eq!(expected, "6");
    let stdout = run_generated_crate("rd69_declared", &rust, &main_that_prints("rd69_declared"));
    assert_eq!(
        stdout.trim(),
        expected,
        "the integer accumulator must print 6"
    );
}

#[test]
fn an_integer_generator_accumulator_stays_an_integer() {
    let rust = rust_of(GENERIC_INTEGER_GENERATOR_SOURCE);
    let flat = normalized(&rust);
    assert!(
        flat.contains("letmuts:i64=0;"),
        "a generic generator instantiated at `i64` must keep its integer accumulator; got:\n{rust}"
    );
    let expected = node_prints("rd69_igen", GENERIC_INTEGER_GENERATOR_SOURCE);
    assert_eq!(expected, "5");
    let stdout = run_generated_crate("rd69_igen", &rust, &main_that_prints("rd69_igen"));
    assert_eq!(
        stdout.trim(),
        expected,
        "the integer generator must print 5"
    );
}
