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
        "the f32 dialect must compile through the full pipeline; got {:?}",
        out.diagnostics
    );
    out.rust_source
        .expect("emit-crate must populate rust_source")
}

fn normalized(rust: &str) -> String {
    rust.chars()
        .filter(|character| !character.is_whitespace())
        .collect()
}

fn node_prints(label: &str, source: &str, call: &str) -> String {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_rd51_f32_{}_{}_{}",
        std::process::id(),
        label,
        counter
    ));
    std::fs::create_dir_all(&dir).expect("create the node fixture directory");
    let _directory = NodeFixtureDirectory(dir.clone());
    let file = dir.join("fixture.ts");
    std::fs::write(&file, format!("{source}\nconsole.log(String({call}));\n"))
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

fn assert_node_prints(label: &str, source: &str, call: &str, expected: &str) {
    assert_eq!(
        node_prints(label, source, call),
        expected,
        "{label}: `node --experimental-strip-types` v26.13.1 erases the f32 annotation and prints \
         {expected} for `{call}`"
    );
}

fn run_checks(package: &str, source: &str, checks: &str) {
    let rust = rust_of(source);
    let main = format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\nstruct NoHost;\nimpl Host for NoHost {{}}\n\n\
         fn main() {{\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n{checks}    println!(\"ok\");\n}}\n"
    );
    let stdout = run_generated_crate(package, &rust, &main);
    assert!(stdout.contains("ok"), "got stdout:\n{stdout}");
}

const DOUBLE_SOURCE: &str = "
export function inferredDouble(): number { const x = 0.1; const y = 0.2; const z = x + y; return z; }
";

const F32_SOURCE: &str = "
export function returnedF32Sum(): number { const x: f32 = 0.1; const y: f32 = 0.2; return x + y; }
export function inferredFromF32(): number { const x: f32 = 0.1; const y: f32 = 0.2; const z = x + y; return z; }
export function f32Destination(): number { const x: f32 = 0.1; const y: f32 = 0.2; const z: f32 = x + y; return z; }
export function chainedProduct(): number { const x: f32 = 0.1; const y: f32 = 0.2; const z: f32 = 0.05; return (x + y) * z; }
export function mixedWidths(): number { const x: f32 = 0.1; const y = 0.2; const z = x + y; return z; }
export function f32Param(x: f32, y: f32): number { const z = x + y; return z; }
export function f32Return(x: f32, y: f32): f32 { return x + y; }
export function f32Comparison(): boolean { const x: f32 = 0.1; const y: f32 = 0.2; return x + y === 0.3; }
export function f32Order(): boolean { const x: f32 = 0.1; const y: f32 = 0.2; return x < y; }
export function f32Floor(): number { const x: f32 = 0.1; return Math.floor(x + 0.2); }
export function f32Array(): number { const p: f32 = 0.1; const q: f32 = 0.2; const arr: f32[] = [p, q]; const z = arr[0] + arr[1]; return z; }
export function f32Narrow(n: number): f32 { return n; }
export function f32Narrowed(): number { const x: f32 = f32Narrow(0.1 + 0.2); return x; }
export function f32Accumulator(): number { let s: f32 = 0; for (let n = 0; n < 3; n++) { s = s + 0.1; } return s; }
export class Box { v: f32 = 0; }
export function f32Field(): number { const b = new Box(); b.v = 0.1; const y: f32 = 0.2; const z = b.v + y; return z; }
export function f32Third(): number { const x: f32 = 1 / 3; return x; }
export function f32Div(): number { const x: f32 = 1; const y: f32 = 3; return x / y; }
export function f32Mod(): number { const x: f32 = 7; const y: f32 = 4; return x % y; }
export function f32Pow(): number { const x: f32 = 3; const y: f32 = 4; return x ** y; }
export function f32IntoI64(): i64 { const x: f32 = 1.5; const y: f32 = 0.5; return x + y; }
function identity<T>(x: T): T { return x; }
function takesNumber(n: number): number { return n; }
export function f32AsArgument(): number { const x: f32 = 1 / 3; return takesNumber(x); }
export function f32Generic(): number { const x: f32 = 0.1; return identity(x); }
export function f32NumberArray(): number { const x: f32 = 0.1; const arr: number[] = [x]; return arr[0]; }
";

#[test]
fn a_plain_double_sum_in_an_inferred_local_matches_node() {
    assert_node_prints(
        "rd51_double",
        DOUBLE_SOURCE,
        "inferredDouble()",
        "0.30000000000000004",
    );
    run_checks(
        "rd51_double",
        DOUBLE_SOURCE,
        r"    assert_eq!(rd51_double::inferredDouble(&ctx), 0.30000000000000004_f64);
",
    );
}

#[test]
fn f32_arithmetic_in_an_inferred_local_is_a_double() {
    assert_node_prints(
        "rd51_inferred",
        F32_SOURCE,
        "inferredFromF32()",
        "0.30000000000000004",
    );
    let rust = normalized(&rust_of(F32_SOURCE));
    assert!(
        rust.contains("letz:f64=((x)asf64)+((y)asf64);"),
        "the inferred type of `f32 + f32` must be `number`, so the local must be declared `f64` \
         and the sum must be computed in `f64`; got:\n{rust}"
    );
    run_checks(
        "rd51_inferred",
        F32_SOURCE,
        r"    assert_eq!(rd51_inferred::inferredFromF32(&ctx), 0.30000000447034836_f64);
",
    );
}

#[test]
fn f32_arithmetic_returned_as_number_is_computed_in_double() {
    assert_node_prints(
        "rd51_returned",
        F32_SOURCE,
        "returnedF32Sum()",
        "0.30000000000000004",
    );
    assert_node_prints("rd51_div", F32_SOURCE, "f32Div()", "0.3333333333333333");
    let rust = normalized(&rust_of(F32_SOURCE));
    assert!(
        rust.contains("return((x)asf64)+((y)asf64);"),
        "an `f32` operand must be widened once and the operator must run on `f64`; got:\n{rust}"
    );
    run_checks(
        "rd51_returned",
        F32_SOURCE,
        r"    assert_eq!(rd51_returned::returnedF32Sum(&ctx), 0.30000000447034836_f64);
    assert_eq!(rd51_returned::f32Div(&ctx), 0.3333333333333333_f64);
    assert_eq!(rd51_returned::f32Mod(&ctx), 3.0_f64);
    assert_eq!(rd51_returned::f32Pow(&ctx), 81.0_f64);
",
    );
}

#[test]
fn an_explicit_f32_destination_narrows_the_double_result_once() {
    assert_node_prints(
        "rd51_destination",
        F32_SOURCE,
        "f32Destination()",
        "0.30000000000000004",
    );
    let rust = normalized(&rust_of(F32_SOURCE));
    assert!(
        rust.contains("letz:f32=((((x)asf64)+((y)asf64))asf32);"),
        "a declared `f32` local is the only place that may narrow, and it must narrow the `f64` \
         sum exactly once; got:\n{rust}"
    );
    assert!(
        rust.contains("pubfnf32Return<'a>(__ctx:&ts_aot_runtime::Ctx<'a>,x:f32,y:f32)->f32")
            && rust.contains("return((((x)asf64)+((y)asf64))asf32);"),
        "an `f32` return type is an explicit narrowing destination and must narrow the `f64` sum; \
         got:\n{rust}"
    );
    assert!(
        rust.contains("letx:f32=<f32>::from_bits(__slot_0asu32);")
            && rust.contains("let__result:f32=f32Return(__ctx,x,y);__result.to_bits()asu64"),
        "the `f32` dispatch ABI must keep reading a 32-bit payload and writing the f32 bit pattern \
         widened to `u64`; got:\n{rust}"
    );
    run_checks(
        "rd51_destination",
        F32_SOURCE,
        r"    assert_eq!(rd51_destination::f32Destination(&ctx), 0.30000001192092896_f64);
    assert_eq!(rd51_destination::f32Return(&ctx, 0.1, 0.2) as f64, 0.30000001192092896_f64);
    assert_eq!(rd51_destination::f32Narrowed(&ctx), 0.30000001192092896_f64);
    assert_eq!(rd51_destination::f32Param(&ctx, 0.1, 0.2), 0.30000000447034836_f64);
",
    );
}

#[test]
fn f32_storage_keeps_its_narrowed_value() {
    assert_node_prints(
        "rd51_storage",
        F32_SOURCE,
        "f32Third()",
        "0.3333333333333333",
    );
    assert_node_prints("rd51_storage", F32_SOURCE, "f32Generic()", "0.1");
    run_checks(
        "rd51_storage",
        F32_SOURCE,
        r"    assert_eq!(rd51_storage::f32Third(&ctx), 0.3333333432674408_f64);
    assert_eq!(rd51_storage::f32Narrow(&ctx, 1.0 / 3.0) as f64, 0.3333333432674408_f64);
    assert_eq!(rd51_storage::f32AsArgument(&ctx), 0.3333333432674408_f64);
    assert_eq!(rd51_storage::f32Generic(&ctx), 0.10000000149011612_f64);
    assert_eq!(rd51_storage::f32NumberArray(&ctx), 0.10000000149011612_f64);
    assert_eq!(rd51_storage::f32IntoI64(&ctx), 2);
",
    );
}

#[test]
fn mixed_widths_and_chained_arithmetic_stay_in_double() {
    assert_node_prints(
        "rd51_mixed",
        F32_SOURCE,
        "chainedProduct()",
        "0.015000000000000003",
    );
    run_checks(
        "rd51_mixed",
        F32_SOURCE,
        r"    assert_eq!(rd51_mixed::chainedProduct(&ctx), 0.01500000044703484_f64);
    assert_eq!(rd51_mixed::mixedWidths(&ctx), 0.30000000149011613_f64);
",
    );
}

#[test]
fn comparisons_and_math_on_f32_operands_use_doubles() {
    assert_node_prints("rd51_compare", F32_SOURCE, "f32Comparison()", "false");
    assert_node_prints("rd51_compare", F32_SOURCE, "f32Order()", "true");
    assert_node_prints("rd51_compare", F32_SOURCE, "f32Floor()", "0");
    let rust = normalized(&rust_of(F32_SOURCE));
    assert!(
        rust.contains("return(((x)asf64)+((y)asf64))==0.3;"),
        "equality must compare the `f64` sum against the `f64` literal; got:\n{rust}"
    );
    assert!(
        rust.contains("return((x)asf64)<((y)asf64);"),
        "ordering must compare the widened operands; got:\n{rust}"
    );
    run_checks(
        "rd51_compare",
        F32_SOURCE,
        r"    assert!(!rd51_compare::f32Comparison(&ctx));
    assert!(rd51_compare::f32Order(&ctx));
    assert_eq!(rd51_compare::f32Floor(&ctx), 0.0_f64);
",
    );
}

#[test]
fn an_f32_accumulator_narrows_at_its_own_storage() {
    assert_node_prints(
        "rd51_accumulator",
        F32_SOURCE,
        "f32Accumulator()",
        "0.30000000000000004",
    );
    let rust = normalized(&rust_of(F32_SOURCE));
    assert!(
        rust.contains("=(((s)asf64)+0.1)asf32;"),
        "each `s = s + 0.1` step must run on `f64` and narrow only when storing back into the \
         declared `f32` accumulator; got:\n{rust}"
    );
    run_checks(
        "rd51_accumulator",
        F32_SOURCE,
        r"    assert_eq!(rd51_accumulator::f32Accumulator(&ctx), 0.30000001192092896_f64);
",
    );
}

#[test]
fn f32_array_elements_and_fields_widen_to_double() {
    assert_node_prints(
        "rd51_places",
        F32_SOURCE,
        "f32Array()",
        "0.30000000000000004",
    );
    let rust = normalized(&rust_of(F32_SOURCE));
    assert!(
        rust.contains(
            "letz:f64=((__ts_aot_array_read::<f32>(&(arr),0asi64))asf64)+\
             ((__ts_aot_array_read::<f32>(&(arr),1asi64))asf64);"
        ),
        "an `f32` array element must be widened to `f64` before the sum; got:\n{rust}"
    );
    assert!(
        rust.contains("letz:f64=((b.v.borrow().clone())asf64)+((y)asf64);"),
        "an `f32` field must be widened to `f64` before the sum; got:\n{rust}"
    );
    run_checks(
        "rd51_places",
        F32_SOURCE,
        r"    assert_eq!(rd51_places::f32Array(&ctx), 0.30000000447034836_f64);
    assert_eq!(rd51_places::f32Field(&ctx), 0.30000000447034836_f64);
",
    );
}

const F32_WRITE_SOURCE: &str = "
export class Holder { v: f32 = 0; }
export function f32ElementWrite(): number { const x: f32 = 0.1; const y: f32 = 0.2; const arr: f32[] = [0]; arr[0] = x + y; return arr[0]; }
export function f32FieldWrite(): number { const x: f32 = 0.1; const y: f32 = 0.2; const h = new Holder(); h.v = x + y; return h.v; }
export function f32ParamWrite(a: f32, b: f32): number { let z: f32 = 0; z = a + b; return z; }
export function f32Compound(): number { let x: f32 = 0.1; x += 0.2; return x; }
export function f32Negated(): number { const x: f32 = 0.1; const y: f32 = 0.2; return -(x + y); }
export function f32Nested(): number { const x: f32 = 0.1; const y: f32 = 0.2; const w: f32 = 0.05; const z: f32 = x + y; return z + w; }
";

#[test]
fn writing_an_f64_result_back_into_f32_storage_narrows_once() {
    assert_node_prints(
        "rd51_write",
        F32_WRITE_SOURCE,
        "f32ElementWrite()",
        "0.30000000000000004",
    );
    assert_node_prints(
        "rd51_write",
        F32_WRITE_SOURCE,
        "f32Negated()",
        "-0.30000000000000004",
    );
    let rust = normalized(&rust_of(F32_WRITE_SOURCE));
    assert!(
        rust.contains("f32=(((x)asf64)+((y)asf64))asf32;"),
        "an `f32` array element, field or parameter must narrow the `f64` result once; got:\n{rust}"
    );
    assert!(
        rust.contains("f32=(((a)asf64)+((b)asf64))asf32;"),
        "assigning to a declared `f32` local must narrow the `f64` result once; got:\n{rust}"
    );
    assert!(
        rust.contains("f32=x;")
            && rust.contains("f32=((((__tmp1)asf64)+(((0.2asf32))asf64))asf32);"),
        "a compound update on an `f32` variable must narrow once at its own storage; got:\n{rust}"
    );
    assert!(
        rust.contains("return-((((x)asf64)+((y)asf64)));"),
        "negating an inferred expression must not re-narrow it to `f32`; got:\n{rust}"
    );
    assert!(
        rust.contains("return((z)asf64)+((w)asf64);"),
        "reading a declared `f32` local back must widen, so the following sum stays in `f64`; \
         got:\n{rust}"
    );
    run_checks(
        "rd51_write",
        F32_WRITE_SOURCE,
        r"    assert_eq!(rd51_write::f32ElementWrite(&ctx), 0.30000001192092896_f64);
    assert_eq!(rd51_write::f32FieldWrite(&ctx), 0.30000001192092896_f64);
    assert_eq!(rd51_write::f32ParamWrite(&ctx, 0.1, 0.2), 0.30000001192092896_f64);
    assert_eq!(rd51_write::f32Compound(&ctx), 0.30000001192092896_f64);
    assert_eq!(rd51_write::f32Negated(&ctx), -0.30000000447034836_f64);
    assert_eq!(rd51_write::f32Nested(&ctx), 0.350000012665987_f64);
",
    );
}
