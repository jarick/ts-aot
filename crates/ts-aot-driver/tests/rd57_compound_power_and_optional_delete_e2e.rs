use std::fmt::Write as _;
use std::sync::atomic::{AtomicU64, Ordering};

use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};
use ts_aot_test_support::{run_generated_crate, run_generated_crate_output};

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

fn normalized_function(rust: &str, name: &str) -> String {
    let flat = normalized(rust);
    let marker = format!("pubfn{name}<'a>");
    let start = flat
        .find(&marker)
        .unwrap_or_else(|| panic!("the generated crate must define `{name}`; got:\n{rust}"));
    let body = &flat[start..];
    let end = body[marker.len()..]
        .find("pubfn")
        .map_or(body.len(), |offset| offset + marker.len());
    body[..end].to_owned()
}

fn node_stdout(label: &str, source: &str, prints: &[&str]) -> Vec<String> {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_rd57_{}_{}_{}",
        std::process::id(),
        label,
        counter
    ));
    std::fs::create_dir_all(&dir).expect("create the node fixture directory");
    let _directory = NodeFixtureDirectory(dir.clone());
    let file = dir.join("fixture.ts");
    let mut tail = String::new();
    for call in prints {
        tail.push_str("console.log(String(");
        tail.push_str(call);
        tail.push_str("()));\n");
    }
    std::fs::write(&file, format!("{source}\n{tail}")).expect("write the node fixture");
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
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|line| line.trim().to_owned())
        .collect()
}

fn runtime_main(body: &str) -> String {
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\nstruct NoHost;\nimpl Host for NoHost {{}}\n\n\
         fn main() {{\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n{body}}}\n"
    )
}

fn prints(package: &str, calls: &[&str]) -> String {
    let mut body = String::new();
    for call in calls {
        let _ = writeln!(body, "    println!(\"{{}}\", {package}::{call}(&ctx));");
    }
    body
}

const COMPOUND_POWER_SOURCE: &str = "
class Holder { s: i64 = 4; t = 4; }
export function declaredI64Half(): number { let x: i64 = 4; x **= 0.5; return x; }
export function declaredI64Two(): number { let x: i64 = 4; x **= 2; return x; }
export function declaredI64Neg(): number { let x: i64 = 4; x **= -1; return x; }
export function declaredI64Chained(): number { let x: i64 = 4; x **= 3 ** 2; return x; }
export function declaredU8Half(): number { let x: u8 = 4; x **= 0.5; return x; }
export function declaredNumberHalf(): number { let x: number = 4; x **= 0.5; return x; }
export function declaredF32Half(): number { let x: f32 = 4; x **= 0.5; return x; }
export function inferredHalf(): number { let x = 4; x **= 0.5; return x; }
export function inferredNeg(): number { let x = 4; x **= -1; return x; }
export function declaredFieldHalf(): number { const h = new Holder(); h.s **= 0.5; return h.s; }
export function inferredFieldHalf(): number { const h = new Holder(); h.t **= 0.5; return h.t; }
export function inferredFieldNeg(): number { const h = new Holder(); h.t **= -1; return h.t; }
export function inferredPlainNeg(): number { let x = 4; x = x ** -1; return x; }
export function declaredPlainNeg(): number { let x: i64 = 4; x = x ** -1; return x; }
";

const COMPOUND_POWER_CALLS: &[&str] = &[
    "declaredI64Half",
    "declaredI64Two",
    "declaredI64Neg",
    "declaredI64Chained",
    "declaredU8Half",
    "declaredNumberHalf",
    "declaredF32Half",
    "inferredHalf",
    "inferredNeg",
    "declaredFieldHalf",
    "inferredFieldHalf",
    "inferredFieldNeg",
    "inferredPlainNeg",
    "declaredPlainNeg",
];

#[test]
fn a_compound_power_raises_the_receiver_to_the_exponent_in_floating_point() {
    let rust = rust_of(COMPOUND_POWER_SOURCE);
    let flat = normalized(&rust);
    assert!(
        flat.contains("__ts_aot_math_pow"),
        "`**=` must lower to the same power helper as `**`; got:\n{rust}"
    );
    assert!(
        !flat.contains("(0.5asi64)"),
        "the exponent must not be narrowed to the integer target before the power: the old \
         lowering produced the narrowed exponent and computed `4 ** 0`, which is 1 instead of \
         node's 2; got:\n{rust}"
    );
    let expected = node_stdout(
        "compound_power",
        COMPOUND_POWER_SOURCE,
        COMPOUND_POWER_CALLS,
    );
    assert_eq!(
        expected,
        vec![
            "2", "16", "0.25", "262144", "2", "2", "2", "2", "0.25", "2", "2", "0.25", "0.25",
            "0.25"
        ],
        "node --experimental-strip-types evaluates the power assignments"
    );
    let stdout = run_generated_crate(
        "rd57_compound_power",
        &rust,
        &runtime_main(&prints("rd57_compound_power", COMPOUND_POWER_CALLS)),
    );
    let printed: Vec<String> = stdout.lines().map(|line| line.trim().to_owned()).collect();
    assert_eq!(
        printed,
        vec![
            "2", "16", "0", "262144", "2", "2", "2", "2", "0", "2", "2", "0.25", "0", "0"
        ],
        "the exponent is no longer narrowed, so `x **= 0.5` raises 4 to 0.5 and matches node's 2; \
         the two node divergences left are the dialect's own narrowing and widening rules: a \
         declared integer place narrows the power result on the write (`4 **= -1` is 0.25 \
         narrowed to 0), and an inferred place widens only for a float-valued exponent, so an \
         integer exponent keeps it integer"
    );
    assert_eq!(
        printed[8], printed[12],
        "`x **= -1` must follow the same rule as `x = x ** -1` on an inferred local"
    );
    assert_eq!(
        printed[2], printed[13],
        "`x **= -1` must follow the same rule as `x = x ** -1` on a declared local"
    );
}

const DEFAULT_PARAM_SOURCE: &str = "
export function f(a: i64 = 1): number { a = 2.5; return a; }
export function g(a: i64): number { a = 2.5; return a; }
export function h(a = 1): number { a = 2.5; return a; }
export function callDefault(): number { return f(); }
export function callExplicit(): number { return f(3); }
export function callPlain(): number { return g(1); }
export function callInferred(): number { return h(); }
";

const DEFAULT_PARAM_CALLS: &[&str] = &["callDefault", "callExplicit", "callPlain", "callInferred"];

#[test]
fn a_defaulted_annotated_parameter_keeps_its_declared_width() {
    let rust = rust_of(DEFAULT_PARAM_SOURCE);
    let flat = normalized(&rust);
    let f = normalized_function(&rust, "f");
    assert!(
        flat.contains("pubfnf<'a>(__ctx:&ts_aot_runtime::Ctx<'a>,a:Option<i64>)->f64"),
        "the parameter default keeps the `Option<i64>` ABI of a defaulted parameter; got:\n{rust}"
    );
    assert!(
        f.contains("letmuta_:i64="),
        "the parameter-storage local of an annotated parameter must keep the declared type, so \
         the later float write narrows; got:\n{f}"
    );
    assert!(
        !f.contains("a_:f64"),
        "the parameter-storage local of an annotated parameter must not be widened; got:\n{f}"
    );
    let h = normalized_function(&rust, "h");
    assert!(
        h.contains("letmuta_:f64="),
        "an unannotated parameter keeps the inference rule it had, so its storage still widens \
         and matches node; got:\n{h}"
    );
    let expected = node_stdout("default_param", DEFAULT_PARAM_SOURCE, DEFAULT_PARAM_CALLS);
    assert_eq!(
        expected,
        vec!["2.5", "2.5", "2.5", "2.5"],
        "node --experimental-strip-types evaluates every accumulator to 2.5"
    );
    let stdout = run_generated_crate(
        "rd57_default_param",
        &rust,
        &runtime_main(&prints("rd57_default_param", DEFAULT_PARAM_CALLS)),
    );
    let printed: Vec<String> = stdout.lines().map(|line| line.trim().to_owned()).collect();
    assert_eq!(
        printed,
        vec!["2", "2", "2", "2.5"],
        "the annotated parameter narrows 2.5 to its declared `i64` whether or not it has a \
         default, exactly like `g`, while the unannotated parameter follows node"
    );
}

const OPTIONAL_DELETE_SOURCE: &str = "
class C { x?: number; constructor() { this.x = 1; } }
class B { v?: number; }
class A { b?: B; constructor() { this.b = new B(); } }
function pick(): C | null { return new C(); }
export function nullReceiver(): number { const c: C | null = new C(); delete c?.x; return c!.x === undefined ? 2 : 3; }
export function undefinedReceiver(): number { const c: C | undefined = new C(); delete c?.x; return c!.x === undefined ? 2 : 3; }
export function paramReceiver(c: C | undefined): number { delete c?.x; return c!.x === undefined ? 2 : 3; }
export function callParamReceiver(): number { return paramReceiver(new C()); }
export function nullishReceiver(): number { const c: C | null = null; delete c?.x; return 2; }
export function callReceiver(): number { delete pick()?.x; return 6; }
export function nestedReceiver(): number { const a: A | null = new A(); delete a?.b?.v; return a!.b!.v === undefined ? 8 : 9; }
export function nullableRead(): number { const c: C | null = new C(); delete c?.x; return c.x === undefined ? 2 : 3; }
export function nullableParamRead(c: C | undefined): number { delete c?.x; return c.x === undefined ? 2 : 3; }
export function callNullableRead(): number { return nullableParamRead(new C()); }
export function nullableNestedRead(): number { const a: A | null = new A(); return a.b.v === undefined ? 8 : 9; }
";

const OPTIONAL_DELETE_CALLS: &[&str] = &[
    "nullReceiver",
    "undefinedReceiver",
    "callParamReceiver",
    "nullishReceiver",
    "callReceiver",
    "nestedReceiver",
    "nullableRead",
    "callNullableRead",
    "nullableNestedRead",
];

#[test]
fn deleting_through_an_optional_chain_on_an_optional_receiver_works() {
    let rust = rust_of(OPTIONAL_DELETE_SOURCE);
    for name in ["nullReceiver", "undefinedReceiver", "paramReceiver"] {
        let body = normalized_function(&rust, name);
        assert!(
            body.contains("is_some()")
                && body.contains("borrow_mut())=::core::option::Option::None"),
            "`delete c?.x` must guard the write with the receiver's presence and really clear the \
             field; got for {name}:\n{body}"
        );
    }
    let pick = normalized_function(&rust, "callReceiver");
    assert_eq!(
        pick.matches("pick(__ctx)").count(),
        1,
        "the receiver of `delete pick()?.x` must be evaluated once; got:\n{pick}"
    );
    let nullable = normalized_function(&rust, "nullableRead");
    assert!(
        !nullable.contains("notimplemented") && nullable.contains(".clone().unwrap()"),
        "a field read on a receiver whose declared type is `C | null` must unwrap the receiver \
         the way `c!.x` does instead of building field access on the optional itself; got:\n\
         {nullable}"
    );
    let expected = node_stdout(
        "optional_delete",
        OPTIONAL_DELETE_SOURCE,
        OPTIONAL_DELETE_CALLS,
    );
    assert_eq!(
        expected,
        vec!["2", "2", "2", "2", "6", "8", "2", "2", "8"],
        "node --experimental-strip-types evaluates the deletes and the nullable reads"
    );
    let stdout = run_generated_crate(
        "rd57_optional_delete",
        &rust,
        &runtime_main(&prints("rd57_optional_delete", OPTIONAL_DELETE_CALLS)),
    );
    let printed: Vec<String> = stdout.lines().map(|line| line.trim().to_owned()).collect();
    assert_eq!(
        printed, expected,
        "the property must really become absent on a non-null receiver, a nullish receiver must \
         short-circuit, and the receiver must be evaluated once"
    );
}

#[test]
fn deleting_through_an_optional_chain_with_a_statically_null_receiver_is_refused() {
    let out = compile(
        "class C { x?: number; }\nexport function got(): number { const c: null = null; delete c?.x; return 1; }",
    );
    let codes: Vec<&str> = out
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.as_str())
        .collect();
    assert!(
        codes.contains(&"E0423"),
        "a statically null receiver has no deletable field, so the target must refuse it with \
         its own diagnostic instead of an internal emission error; got {codes:?}"
    );
    assert!(
        out.rust_source.is_none(),
        "a refused delete must not emit rust"
    );
}

const BIGINT_POW_SOURCE: &str = "
class Holder { b: bigint = 2n; }
export function assignVariable(): number { let b: bigint = 2n; let e: bigint = 3n; b **= e; return Number(b); }
export function assignLiteral(): number { let b: bigint = 2n; b **= 3n; return Number(b); }
export function assignPlain(): number { let b: bigint = 2n; let e: bigint = 3n; b = b ** e; return Number(b); }
export function assignField(): number { const h = new Holder(); h.b **= 3n; return Number(h.b); }
";

const BIGINT_POW_CALLS: &[&str] = &[
    "assignVariable",
    "assignLiteral",
    "assignPlain",
    "assignField",
];

#[test]
fn a_bigint_compound_power_routes_through_the_bigint_exponentiation() {
    let rust = rust_of(BIGINT_POW_SOURCE);
    let flat = normalized(&rust);
    assert!(
        flat.contains("__ts_aot_bigint_pow"),
        "`b **= e` on BigInt operands must lower to the BigInt exponentiation; got:\n{rust}"
    );
    assert!(
        !flat.contains("__ts_aot_math_pow"),
        "`b **= e` on BigInt operands must not lower to the floating point power helper, which \
         cannot take a BigIntHandle; got:\n{rust}"
    );
    let expected = node_stdout("bigint_pow", BIGINT_POW_SOURCE, BIGINT_POW_CALLS);
    assert_eq!(
        expected,
        vec!["8", "8", "8", "8"],
        "node evaluates `2n **= 3n` to 8n"
    );
    let stdout = run_generated_crate(
        "rd57_bigint_pow",
        &rust,
        &runtime_main(&prints("rd57_bigint_pow", BIGINT_POW_CALLS)),
    );
    let printed: Vec<String> = stdout.lines().map(|line| line.trim().to_owned()).collect();
    assert_eq!(printed, expected, "the generated crate must print node's 8");
}

#[test]
fn a_negative_bigint_exponent_of_a_compound_power_refuses_at_runtime_like_node() {
    let source =
        "export function got(): number { let b: bigint = 2n; b **= -1n; return Number(b); }";
    let rust = rust_of(source);
    let output = run_generated_crate_output(
        "rd57_bigint_negative",
        &rust,
        &runtime_main("    println!(\"{}\", rd57_bigint_negative::got(&ctx));\n"),
    );
    assert!(
        !output.status.success(),
        "node throws a RangeError for `2n **= -1n`, so the crate must not print a value; stdout:\n{}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("RangeError"),
        "the runtime must report node's RangeError; stderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn mixing_a_bigint_target_with_a_number_exponent_is_refused() {
    let out = compile(
        "export function got(): number { let b: bigint = 2n; b **= 0.5; return Number(b); }",
    );
    let codes: Vec<&str> = out
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.as_str())
        .collect();
    assert!(
        codes.contains(&"E0408"),
        "JavaScript throws a TypeError for a mixed BigInt and number exponentiation, so the \
         target must refuse the assignment instead of emitting a cast; got {codes:?}"
    );
    assert!(
        out.rust_source.is_none(),
        "a refused compound power must not emit rust"
    );
}
