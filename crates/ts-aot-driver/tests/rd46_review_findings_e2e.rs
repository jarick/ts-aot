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
        "ts_aot_rd46_{}_{}_{}",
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

const STATIC_TAG_SOURCE: &str = r"
class C {
  static tagSame(s: string[], v: number): number { return v; }
  static tagZero(s: string[]): number { return s.length; }
  static tagZeroParam(): number { return 7; }
  static tagTwo(s: string[], a: number, b: number): number { return a * 10 + b; }
  static tagNoSub(s: string[]): string { return s[0]; }
  static tagI64(s: string[], v: i64): i64 { return v + 1; }
  static tagStr(s: string[], v: number): string { return s[0]; }
}
class Base { static tagBase(s: string[], v: number): number { return v + 100; } }
class Derived extends Base { }
export function same(): number { const x: u8 = 5; return C.tagSame`v=${~(-x)}`; }
export function derived(): number { const x: u8 = 5; return Derived.tagBase`v=${~(-x)}`; }
export function zeroSub(): number { return C.tagZero`ab`; }
export function zeroParam(): number { return C.tagZeroParam`ab`; }
export function twoSub(): number { return C.tagTwo`a${1}b${2}`; }
export function noSub(): string { return C.tagNoSub`ab`; }
export function i64Tag(): i64 { const x: u8 = 5; return C.tagI64`v=${~(-x)}`; }
export function strTag(): string { return C.tagStr`v=${2}`; }
";

#[test]
fn a_static_method_tag_passes_the_context_and_matches_node() {
    let rust = rust_of(STATIC_TAG_SOURCE);
    let flat = normalized(&rust);
    for callee in [
        "C__tagSame(__ctx,",
        "C__tagZero(__ctx,",
        "C__tagTwo(__ctx,",
        "C__tagNoSub(__ctx,",
        "C__tagI64(__ctx,",
        "C__tagStr(__ctx,",
        "Derived__tagBase(__ctx,",
    ] {
        assert!(
            flat.contains(callee),
            "a static-method tag must pass `__ctx` first, got:\n{rust}"
        );
    }
    assert!(
        flat.contains("C__tagZeroParam(__ctx)"),
        "a static-method tag declared without parameters must still pass `__ctx`, got:\n{rust}"
    );
    assert!(
        !flat.contains(":()="),
        "a static-method tag result must not be typed as the erased unit, got:\n{rust}"
    );
    let calls: Vec<String> = [
        "same()",
        "derived()",
        "zeroSub()",
        "zeroParam()",
        "twoSub()",
        "noSub()",
        "i64Tag()",
        "strTag()",
    ]
    .iter()
    .map(|call| (*call).to_owned())
    .collect();
    let body = "    println!(\"{}\", rd46_static_tags::same(&ctx));\n    \
                println!(\"{}\", rd46_static_tags::derived(&ctx));\n    \
                println!(\"{}\", rd46_static_tags::zeroSub(&ctx));\n    \
                println!(\"{}\", rd46_static_tags::zeroParam(&ctx));\n    \
                println!(\"{}\", rd46_static_tags::twoSub(&ctx));\n    \
                println!(\"{}\", rd46_static_tags::noSub(&ctx).to_std_string_lossy());\n    \
                println!(\"{}\", rd46_static_tags::i64Tag(&ctx));\n    \
                println!(\"{}\", rd46_static_tags::strTag(&ctx).to_std_string_lossy());\n";
    let main = preamble(body);
    run_matching_node(
        "rd46_static_tags",
        "rd46_static_tags",
        STATIC_TAG_SOURCE,
        &calls,
        &main,
    );
}

const PREVIOUS_FORMS_SOURCE: &str = r"
export function after(): number { const x: u8 = 5; return tagAfter`v=${~(-x)}`; }
function tagAfter(s: string[], v: number): number { return v; }
function tagBefore(s: string[], v: number): number { return v + 1; }
export function before(): number { const x: u8 = 5; return tagBefore`v=${~(-x)}`; }
export function fnExpr(): number { const tagNum = function (s: string[], v: number): number { return v + 2; }; const x: u8 = 5; return tagNum`v=${~(-x)}`; }
export function arrow(): number { const tagNum = (s: string[], v: number): number => v + 3; const x: u8 = 5; return tagNum`v=${~(-x)}`; }
export function nested(): number { function tagNum(s: string[], v: number): number { return v + 4; } const x: u8 = 5; return tagNum`v=${~(-x)}`; }
";

#[test]
fn previously_fixed_tag_forms_still_build_and_match_node() {
    let rust = rust_of(PREVIOUS_FORMS_SOURCE);
    let flat = normalized(&rust);
    assert!(
        flat.contains("tagAfter(__ctx,") && flat.contains("tagBefore(__ctx,"),
        "a global function tag must pass `__ctx`, got:\n{rust}"
    );
    assert!(
        !flat.contains(":()="),
        "a function-valued tag must keep its return type, got:\n{rust}"
    );
    let calls: Vec<String> = ["after()", "before()", "fnExpr()", "arrow()", "nested()"]
        .iter()
        .map(|call| (*call).to_owned())
        .collect();
    let body = "    println!(\"{}\", rd46_previous_forms::after(&ctx));\n    \
                println!(\"{}\", rd46_previous_forms::before(&ctx));\n    \
                println!(\"{}\", rd46_previous_forms::fnExpr(&ctx));\n    \
                println!(\"{}\", rd46_previous_forms::arrow(&ctx));\n    \
                println!(\"{}\", rd46_previous_forms::nested(&ctx));\n";
    let main = preamble(body);
    run_matching_node(
        "rd46_previous_forms",
        "rd46_previous_forms",
        PREVIOUS_FORMS_SOURCE,
        &calls,
        &main,
    );
}
