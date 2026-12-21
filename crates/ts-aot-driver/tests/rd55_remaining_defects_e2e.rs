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

fn node_lines(label: &str, source: &str, calls: &[&str]) -> Vec<String> {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_rd55_{}_{}_{}",
        std::process::id(),
        label,
        counter
    ));
    std::fs::create_dir_all(&dir).expect("create the node fixture directory");
    let _directory = NodeFixtureDirectory(dir.clone());
    let file = dir.join("fixture.ts");
    let mut script = String::from(source);
    for call in calls {
        let _ = writeln!(script, "console.log(String({call}()));");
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

fn aot_lines(package: &str, rust: &str, prints: &[String]) -> Vec<String> {
    let mut body = String::new();
    for print in prints {
        let _ = writeln!(body, "    println!(\"{{}}\", {print});");
    }
    let stdout = run_generated_crate(package, rust, &preamble(&body));
    stdout.lines().map(|line| line.trim().to_owned()).collect()
}

fn numeric_prints(package: &str, calls: &[&str]) -> Vec<String> {
    calls
        .iter()
        .map(|call| format!("{package}::{call}(&ctx)"))
        .collect()
}

fn string_prints(package: &str, calls: &[&str]) -> Vec<String> {
    calls
        .iter()
        .map(|call| format!("{package}::{call}(&ctx).to_string_lossy()"))
        .collect()
}

fn assert_accumulator_temporaries_are_typed(label: &str, rust: &str, typed: &[&str]) {
    let flat = normalized(rust);
    assert!(
        !flat.contains(":()"),
        "{label}: no lowered temporary may carry the erased unit type, got:\n{rust}"
    );
    for needle in typed {
        assert!(
            flat.contains(needle),
            "{label}: the accumulator temporary must carry its declared type `{needle}`, got:\n{rust}"
        );
    }
}

fn assert_refused_with(label: &str, source: &str, code: &str, needle: &str) {
    let out = compile(source);
    let codes: Vec<&str> = out
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.as_str())
        .collect();
    assert!(
        codes.contains(&code),
        "{label}: expected a {code} diagnostic; got {:?}",
        out.diagnostics
    );
    let joined = out
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.message.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        joined.contains(needle),
        "{label}: expected the diagnostic to mention {needle:?}; got:\n{joined}"
    );
    assert!(
        out.rust_source.is_none(),
        "{label}: a refused source must not emit rust; got:\n{}",
        out.rust_source.unwrap_or_default()
    );
}

const ACCUMULATOR_SOURCE: &str = r"
function chained(x: number, y: number, z: number): number { let acc = x * 2 + 1; acc = acc + x + y + z; return acc; }
function fromArray(a: number[]): number { let acc = a[0] * a[1]; acc = acc + a[2] + a[3]; return acc; }
function triple(x: number): number { return x * 3; }
function fromCall(x: number, y: number): number { let acc = triple(x); acc = acc + y + 1; return acc; }
function compound(x: number, y: number, z: number): number { let acc = x + y; acc += z + 1; return acc; }
function fromConditional(x: number): number { let acc = x > 0 ? 1 : 2; acc = acc + 1; return acc; }
function fromLogical(x: number): number { let acc = x || 1; acc = acc + 1; return acc; }
class Box { v: number = 4; }
function fromField(b: Box): number { let acc = b.v * 2; acc = acc + 1; return acc; }
export function chainedCase(): number { return chained(2, 3, 4); }
export function fromArrayCase(): number { return fromArray([2, 3, 4, 5]); }
export function fromCallCase(): number { return fromCall(2, 3); }
export function compoundCase(): number { return compound(2, 3, 4); }
export function fromConditionalCase(): number { return fromConditional(5); }
export function fromLogicalCase(): number { return fromLogical(5); }
export function fromFieldCase(): number { return fromField(new Box()); }
";

const ACCUMULATOR_CALLS: &[&str] = &[
    "chainedCase",
    "fromArrayCase",
    "fromCallCase",
    "compoundCase",
    "fromConditionalCase",
    "fromLogicalCase",
    "fromFieldCase",
];

#[test]
fn rd55_acc_numeric_match_node() {
    let expected = node_lines("rd55_accumulators", ACCUMULATOR_SOURCE, ACCUMULATOR_CALLS);
    assert_eq!(
        expected,
        vec!["14", "15", "10", "10", "2", "6", "9"],
        "node v26.13.1 must produce these accumulator values"
    );
    let rust = rust_of(ACCUMULATOR_SOURCE);
    assert_eq!(
        aot_lines(
            "rd55_acc_numeric",
            &rust,
            &numeric_prints("rd55_acc_numeric", ACCUMULATOR_CALLS)
        ),
        expected,
        "the generated crate must print the node values"
    );
}

#[test]
fn rd55_numeric_accumulator_temporaries_are_not_erased_units() {
    let rust = rust_of(ACCUMULATOR_SOURCE);
    assert_accumulator_temporaries_are_typed(
        "rd55_acc_numeric",
        &rust,
        &[":f64=((acc+x)+y)+z", ":f64=(acc+y)+1.0", ":f64="],
    );
}

const STRING_SOURCE: &str = r#"
function accumulate(a: string, b: string): string { let s = "x" + a; s = s + b + "y"; return s; }
function numericThenString(x: number): string { const t = 3; return t + "x" + x; }
function stringThenNumeric(a: string): string { let s = a; s = s + 1 + 2; return s; }
export function accumulateCase(): string { return accumulate("A", "B"); }
export function numericThenStringCase(): string { return numericThenString(5); }
export function stringThenNumericCase(): string { return stringThenNumeric("a"); }
"#;

const STRING_CALLS: &[&str] = &[
    "accumulateCase",
    "numericThenStringCase",
    "stringThenNumericCase",
];

#[test]
fn rd55_acc_string_match_node() {
    let expected = node_lines("rd55_strings", STRING_SOURCE, STRING_CALLS);
    assert_eq!(
        expected,
        vec!["xABy", "3x5", "a12"],
        "node v26.13.1 must produce these mixed numeric/string values"
    );
    let rust = rust_of(STRING_SOURCE);
    assert_eq!(
        aot_lines(
            "rd55_acc_string",
            &rust,
            &string_prints("rd55_acc_string", STRING_CALLS)
        ),
        expected,
        "the generated crate must print the node values"
    );
}

#[test]
fn rd55_string_accumulator_temporaries_are_not_erased_units() {
    let rust = rust_of(STRING_SOURCE);
    assert_accumulator_temporaries_are_typed(
        "rd55_acc_string",
        &rust,
        &[
            ":ts_aot_runtime::JsString<'a>=__ts_aot_string_concat(__ctx,&s,&b)",
            ":ts_aot_runtime::JsString<'a>=",
        ],
    );
}

const TAGGED_ARITHMETIC_SOURCE: &str = r"
function tag(s: string[], v: number): number { return v * 2; }
export function totalFirst(): number { const total = 3; return total + tag`x${2}`; }
export function tagFirst(): number { const total = 3; return tag`x${2}` + total; }
export function twoTags(): number { return tag`a${1}` + tag`b${2}`; }
";

const TAGGED_ARITHMETIC_CALLS: &[&str] = &["totalFirst", "tagFirst", "twoTags"];

#[test]
fn rd55_tag_add_matches_node() {
    let expected = node_lines(
        "rd55_tagged_addition",
        TAGGED_ARITHMETIC_SOURCE,
        TAGGED_ARITHMETIC_CALLS,
    );
    assert_eq!(
        expected,
        vec!["7", "7", "6"],
        "node v26.13.1 must add the tag's numeric result"
    );
    let rust = rust_of(TAGGED_ARITHMETIC_SOURCE);
    assert_eq!(
        aot_lines(
            "rd55_tag_add",
            &rust,
            &numeric_prints("rd55_tag_add", TAGGED_ARITHMETIC_CALLS)
        ),
        expected,
        "the generated crate must print the node values"
    );
}

#[test]
fn rd55_tag_add_is_not_string_concatenation() {
    let rust = rust_of(TAGGED_ARITHMETIC_SOURCE);
    let flat = normalized(&rust);
    assert!(
        !flat.contains("string_concat"),
        "a numeric tagged template must not be concatenated, got:\n{rust}"
    );
    assert!(
        !flat.contains(":()"),
        "no lowered temporary may carry the erased unit type, got:\n{rust}"
    );
}

const TAGGED_LATE_SOURCE: &str = r"
export function late(): number { const total = 3; return total + tag`x${2}`; }
function tag(s: string[], v: number): number { return v * 2; }
";

#[test]
fn rd55_tag_late_matches_node() {
    let expected = node_lines("rd55_tagged_late", TAGGED_LATE_SOURCE, &["late"]);
    assert_eq!(expected, vec!["7"], "node v26.13.1 must add 3 and 4");
    let rust = rust_of(TAGGED_LATE_SOURCE);
    assert_eq!(
        aot_lines(
            "rd55_tag_late",
            &rust,
            &numeric_prints("rd55_tag_late", &["late"])
        ),
        expected,
        "the generated crate must print the node values"
    );
}

const TAGGED_PLACES_SOURCE: &str = r"
function tag(s: string[], v: number): number { return v * 2; }
function id(x: number): number { return x; }
export function argument(): number { return id(tag`x${2}`); }
export function returned(): number { return tag`r${5}`; }
export function element(): number { const arr: number[] = [tag`y${3}`, tag`z${4}`]; return arr[0] + arr[1]; }
";

const TAGGED_PLACES_CALLS: &[&str] = &["argument", "returned", "element"];

#[test]
fn rd55_tagged_template_as_argument_return_and_element_matches_node() {
    let expected = node_lines(
        "rd55_tagged_places",
        TAGGED_PLACES_SOURCE,
        TAGGED_PLACES_CALLS,
    );
    assert_eq!(
        expected,
        vec!["4", "10", "14"],
        "node v26.13.1 must produce these tagged template values"
    );
    let rust = rust_of(TAGGED_PLACES_SOURCE);
    assert_eq!(
        aot_lines(
            "rd55_tag_places",
            &rust,
            &numeric_prints("rd55_tag_places", TAGGED_PLACES_CALLS)
        ),
        expected,
        "the generated crate must print the node values"
    );
}

const STRING_TAG_SOURCE: &str = r#"
function stag(s: string[]): string { return s[0]; }
export function concatenated(): string { const p = "a"; return p + stag`b`; }
export function reversed(): string { return stag`c` + "d"; }
"#;

#[test]
fn rd55_tag_string_is_concatenated() {
    let calls = ["concatenated", "reversed"];
    let expected = node_lines("rd55_string_tag", STRING_TAG_SOURCE, &calls);
    assert_eq!(
        expected,
        vec!["ab", "cd"],
        "node v26.13.1 must concatenate the tag's string result"
    );
    let rust = rust_of(STRING_TAG_SOURCE);
    assert_eq!(
        aot_lines(
            "rd55_tag_string",
            &rust,
            &string_prints("rd55_tag_string", &calls)
        ),
        expected,
        "the generated crate must print the node values"
    );
}

const VOID_TAG_SOURCE: &str = r"
function vtag(s: string[]): void { }
export function refused(): number { const total = 3; return total + vtag`x`; }
";

#[test]
fn rd55_void_returning_tag_in_addition_is_refused() {
    let expected = node_lines("rd55_tag_void", VOID_TAG_SOURCE, &["refused"]);
    assert_eq!(
        expected,
        vec!["NaN"],
        "node v26.13.1 evaluates `3 + undefined` as NaN, which this target cannot represent"
    );
    assert_refused_with(
        "rd55_tag_void",
        VOID_TAG_SOURCE,
        "E0406",
        "neither a statically known number nor a string",
    );
}
