use std::fmt::Write as _;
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
            emit: EmitStage::Rust,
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
        .expect("emit-rust must populate rust_source")
}

fn normalized(rust: &str) -> String {
    rust.chars().filter(|c| !c.is_whitespace()).collect()
}

fn node_lines(label: &str, source: &str, calls: &[String]) -> Vec<String> {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_rd45_{}_{}_{}",
        std::process::id(),
        label,
        counter
    ));
    std::fs::create_dir_all(&dir).expect("create the node fixture directory");
    let _directory = NodeFixtureDirectory(dir.clone());
    let file = dir.join("fixture.ts");
    let mut script = String::from(source);
    for call in calls {
        let _ = writeln!(script, "console.log(String({call}));");
    }
    script.push('\n');
    std::fs::write(&file, script).expect("write the node fixture");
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

fn preamble(body: &str) -> String {
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\nstruct NoHost;\nimpl Host for NoHost {{}}\n\n\
         fn main() {{\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n{body}}}\n"
    )
}

fn run_matching_node(label: &str, package: &str, source: &str, calls: &[String], main: &str) {
    let expected = node_lines(label, source, calls);
    let rust = rust_of(source);
    let stdout = run_generated_crate(package, &rust, main);
    let actual: Vec<String> = stdout.lines().map(|line| line.trim().to_owned()).collect();
    assert_eq!(
        actual, expected,
        "{label}: the generated crate must print the node values"
    );
}

const TAG_AFTER_SOURCE: &str = r"
export function f(): number { const x: u8 = 5; return tagNum`v=${~(-x)}`; }
function tagNum(s: string[], v: number): number { return v; }
";

#[test]
fn a_tag_declared_after_the_call_emits_the_context_argument_and_matches_node() {
    let rust = rust_of(TAG_AFTER_SOURCE);
    let flat = normalized(&rust);
    assert!(
        flat.contains("tagNum(__ctx,"),
        "a tagged template must pass `__ctx` to the tag, got:\n{rust}"
    );
    assert!(
        !flat.contains(":()="),
        "a tagged template result must not be typed as the erased unit, got:\n{rust}"
    );
    let calls = vec!["f()".to_owned()];
    let main = preamble("    println!(\"{}\", rd45_tag_after::f(&ctx));\n");
    run_matching_node(
        "rd45_tag_after",
        "rd45_tag_after",
        TAG_AFTER_SOURCE,
        &calls,
        &main,
    );
}

const TAG_BEFORE_SOURCE: &str = r"
function tagNum(s: string[], v: number): number { return v; }
export function f(): number { const x: u8 = 5; return tagNum`v=${~(-x)}`; }
";

#[test]
fn a_tag_declared_before_the_call_still_builds_and_matches_node() {
    let calls = vec!["f()".to_owned()];
    let main = preamble("    println!(\"{}\", rd45_tag_before::f(&ctx));\n");
    run_matching_node(
        "rd45_tag_before",
        "rd45_tag_before",
        TAG_BEFORE_SOURCE,
        &calls,
        &main,
    );
}

const TAG_TYPES_SOURCE: &str = r#"
export function i64After(): i64 { const x: u8 = 5; return tagI64`v=${~(-x)}`; }
function tagI64(s: string[], v: i64): i64 { return v + 1; }
export function noSub(): i64 { return tagLen`plain`; }
function tagLen(s: string[]): i64 { return s.length as i64; }
export function zeroArgs(): number { return tag0`x`; }
function tag0(): number { return 7; }
export function voidTag(): i64 { tagVoid`x`; return 1; }
function tagVoid(s: string[]): void { return; }
export function stringTag(): string { return tagStr`v=${2}`; }
function tagStr(s: string[], v: number): string { return "tag:" + v; }
"#;

#[test]
fn tags_declared_after_the_call_keep_their_declared_return_types() {
    let calls: Vec<String> = [
        "i64After()",
        "noSub()",
        "zeroArgs()",
        "voidTag()",
        "stringTag()",
    ]
    .iter()
    .map(|call| (*call).to_owned())
    .collect();
    let body = "    println!(\"{}\", rd45_tag_types::i64After(&ctx));\n    \
                println!(\"{}\", rd45_tag_types::noSub(&ctx));\n    \
                println!(\"{}\", rd45_tag_types::zeroArgs(&ctx));\n    \
                println!(\"{}\", rd45_tag_types::voidTag(&ctx));\n    \
                println!(\"{}\", rd45_tag_types::stringTag(&ctx).to_std_string_lossy());\n";
    let main = preamble(body);
    run_matching_node(
        "rd45_tag_types",
        "rd45_tag_types",
        TAG_TYPES_SOURCE,
        &calls,
        &main,
    );
}

const TAG_LOCAL_SOURCE: &str = r"
export function fnExpr(): number { const tagNum = function (s: string[], v: number): number { return v; }; const x: u8 = 5; return tagNum`v=${~(-x)}`; }
export function arrow(): number { const tagNum = (s: string[], v: number): number => v + 1; const x: u8 = 5; return tagNum`v=${~(-x)}`; }
export function nested(): number { function tagNum(s: string[], v: number): number { return v + 2; } const x: u8 = 5; return tagNum`v=${~(-x)}`; }
";

#[test]
fn a_local_const_function_tag_builds_and_matches_node() {
    let rust = rust_of(TAG_LOCAL_SOURCE);
    let flat = normalized(&rust);
    assert!(
        !flat.contains(":()="),
        "a local function tag must keep its return type, got:\n{rust}"
    );
    let calls: Vec<String> = ["fnExpr()", "arrow()", "nested()"]
        .iter()
        .map(|call| (*call).to_owned())
        .collect();
    let body = "    println!(\"{}\", rd45_tag_local::fnExpr(&ctx));\n    \
                println!(\"{}\", rd45_tag_local::arrow(&ctx));\n    \
                println!(\"{}\", rd45_tag_local::nested(&ctx));\n";
    let main = preamble(body);
    run_matching_node(
        "rd45_tag_local",
        "rd45_tag_local",
        TAG_LOCAL_SOURCE,
        &calls,
        &main,
    );
}

const BIGINT_NEG_SOURCE: &str = r"
export function fromParam(a: bigint): bigint { return -a; }
export function fromLocal(): bigint { const a: bigint = 5n; return -a; }
export function doubleNeg(a: bigint): bigint { return -(-a); }
export function plusOther(a: bigint, b: bigint): bigint { return -a + b; }
export function literal(): bigint { return -1n; }
export function arrayElement(): bigint { const arr: bigint[] = [1n, 2n]; return -arr[0]; }
function identity(a: bigint) { return a; }
export function inferred(a: bigint): bigint { return -identity(a); }
";

const BIGINT_NEG_MAIN: &str = "\
use ts_aot_runtime::{BigIntHandle, Bump, Ctx, Host};\n\n\
struct NoHost;\nimpl Host for NoHost {}\n\n\
fn text(handle: BigIntHandle) -> String {\n    \
ts_aot_runtime::__ts_aot_bigint_to_string(&handle, None)\n}\n\n\
fn main() {\n    \
let host = NoHost;\n    \
let bump = Bump::new();\n    \
let ctx = Ctx { arena: &bump, host: &host };\n    \
println!(\"{}\", text(rd45_bigint_neg::fromParam(&ctx, BigIntHandle::new(\"-5\"))));\n    \
println!(\"{}\", text(rd45_bigint_neg::fromLocal(&ctx)));\n    \
println!(\"{}\", text(rd45_bigint_neg::doubleNeg(&ctx, BigIntHandle::new(\"5\"))));\n    \
println!(\"{}\", text(rd45_bigint_neg::plusOther(&ctx, BigIntHandle::new(\"3\"), BigIntHandle::new(\"10\"))));\n    \
println!(\"{}\", text(rd45_bigint_neg::literal(&ctx)));\n    \
println!(\"{}\", text(rd45_bigint_neg::arrayElement(&ctx)));\n    \
println!(\"{}\", text(rd45_bigint_neg::inferred(&ctx, BigIntHandle::new(\"5\"))));\n}\n";

#[test]
fn bigint_negation_builds_and_matches_node() {
    let rust = rust_of(BIGINT_NEG_SOURCE);
    let flat = normalized(&rust);
    assert!(
        flat.contains("__ts_aot_bigint_neg(&"),
        "BigInt unary negation must call the runtime helper, got:\n{rust}"
    );
    assert!(
        !flat.contains(":()="),
        "BigInt unary negation must keep the BigInt type, got:\n{rust}"
    );
    let calls: Vec<String> = [
        "fromParam(-5n)",
        "fromLocal()",
        "doubleNeg(5n)",
        "plusOther(3n, 10n)",
        "literal()",
        "arrayElement()",
        "inferred(5n)",
    ]
    .iter()
    .map(|call| (*call).to_owned())
    .collect();
    run_matching_node(
        "rd45_bigint_neg",
        "rd45_bigint_neg",
        BIGINT_NEG_SOURCE,
        &calls,
        BIGINT_NEG_MAIN,
    );
}

const BIGINT_NOT_SOURCE: &str = "export function f(a: bigint): bigint { return ~a; }";

const BIGINT_NOT_MAIN: &str = "\
use ts_aot_runtime::{BigIntHandle, Bump, Ctx, Host};\n\n\
struct NoHost;\nimpl Host for NoHost {}\n\n\
fn main() {\n    \
let host = NoHost;\n    \
let bump = Bump::new();\n    \
let ctx = Ctx { arena: &bump, host: &host };\n    \
let value = rd45_bigint_not::f(&ctx, BigIntHandle::new(\"5\"));\n    \
println!(\"{}\", ts_aot_runtime::__ts_aot_bigint_to_string(&value, None));\n}\n";

#[test]
fn bigint_bitnot_is_unchanged_and_matches_node() {
    let rust = rust_of(BIGINT_NOT_SOURCE);
    let flat = normalized(&rust);
    assert!(
        flat.contains("__ts_aot_bigint_not(&"),
        "BigInt `~` must keep calling the runtime helper, got:\n{rust}"
    );
    let calls = vec!["f(5n)".to_owned()];
    run_matching_node(
        "rd45_bigint_not",
        "rd45_bigint_not",
        BIGINT_NOT_SOURCE,
        &calls,
        BIGINT_NOT_MAIN,
    );
}
