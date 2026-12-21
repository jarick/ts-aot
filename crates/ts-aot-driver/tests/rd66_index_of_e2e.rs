use std::fmt::Write as _;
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

fn node_lines(label: &str, script: &str) -> Vec<String> {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_rd66_{}_{}_{}",
        std::process::id(),
        label,
        counter
    ));
    std::fs::create_dir_all(&dir).expect("create the node fixture directory");
    let _directory = NodeFixtureDirectory(dir.clone());
    let file = dir.join("fixture.mjs");
    std::fs::write(&file, script).expect("write the node fixture");
    let output = std::process::Command::new("node")
        .arg(&file)
        .output()
        .expect("run node");
    assert!(
        output.status.success(),
        "{label}: node must run the JavaScript fixture;\nstderr:\n{}",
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

fn aot_lines(package: &str, rust: &str, body: &str) -> Vec<String> {
    let stdout = run_generated_crate(package, rust, &preamble(body));
    stdout.lines().map(|line| line.trim().to_owned()).collect()
}

fn prints(prints: &[&str]) -> String {
    let mut body = String::new();
    for print in prints {
        let _ = writeln!(body, "    println!(\"{{}}\", {print});");
    }
    body
}

fn assert_crate_matches_node(label: &str, package: &str, source: &str, body: &str, script: &str) {
    let rust = rust_of(source);
    let aot = aot_lines(package, &rust, body);
    let node = node_lines(label, script);
    assert_eq!(
        aot, node,
        "{label}: the generated crate must print exactly what node prints"
    );
}

const NUMBER_ARRAY_SOURCE: &str = r"
export function hit(): number { const xs: number[] = [1, 2, 3]; return xs.indexOf(2); }
export function miss(): number { const xs: number[] = [1, 2, 3]; return xs.indexOf(9); }
export function first(): number { const xs: number[] = [7, 8, 9]; return xs.indexOf(7); }
export function duplicate(): number { const xs: number[] = [4, 5, 4, 5]; return xs.indexOf(5); }
export function empty(): number { const xs: number[] = []; return xs.indexOf(1); }
export function literal(): number { return [10, 20, 30].indexOf(20); }
export function parameterised(xs: number[], v: number): number { return xs.indexOf(v); }
";

const NUMBER_ARRAY_NODE: &str = r"
const hit = () => [1, 2, 3].indexOf(2);
const miss = () => [1, 2, 3].indexOf(9);
const first = () => [7, 8, 9].indexOf(7);
const duplicate = () => [4, 5, 4, 5].indexOf(5);
const empty = () => [].indexOf(1);
const literal = () => [10, 20, 30].indexOf(20);
const parameterised = (xs, v) => xs.indexOf(v);
console.log(hit());
console.log(miss());
console.log(first());
console.log(duplicate());
console.log(empty());
console.log(literal());
console.log(parameterised([1, 2, 3], 2));
";

#[test]
fn number_array_index_of_matches_node() {
    let mut body = String::new();
    let _ = writeln!(
        body,
        "    let xs = ts_aot_runtime::Array::new(&ctx, \
         ts_aot_runtime::bumpalo::collections::Vec::from_iter_in([1.0f64, 2.0, 3.0], &bump));"
    );
    let _ = write!(
        body,
        "{}",
        prints(&[
            "rd66_index::hit(&ctx)",
            "rd66_index::miss(&ctx)",
            "rd66_index::first(&ctx)",
            "rd66_index::duplicate(&ctx)",
            "rd66_index::empty(&ctx)",
            "rd66_index::literal(&ctx)",
            "rd66_index::parameterised(&ctx, xs, 2.0)",
        ])
    );
    assert_crate_matches_node(
        "number_array",
        "rd66_index",
        NUMBER_ARRAY_SOURCE,
        &body,
        NUMBER_ARRAY_NODE,
    );
}

const INTEGER_ARRAY_SOURCE: &str = r"
export function i64Hit(): number { const xs: i64[] = [1, 2, 3]; return xs.indexOf(2); }
export function i64Miss(): number { const xs: i64[] = [1, 2, 3]; return xs.indexOf(7); }
export function i64First(): number { const xs: i64[] = [5, 6]; return xs.indexOf(5); }
export function i64Duplicate(): number { const xs: i64[] = [3, 4, 3]; return xs.indexOf(3); }
export function u8Hit(): number { const xs: u8[] = [10, 20, 30]; return xs.indexOf(30); }
export function u8Miss(): number { const xs: u8[] = [10, 20, 30]; return xs.indexOf(11); }
export function u8From(): number { const xs: u8[] = [10, 20, 30, 20]; return xs.indexOf(20, 2); }
export function u8FractionalFrom(): number { const xs: u8[] = [10, 20, 30, 20]; return xs.indexOf(20, 1.5); }
";

const INTEGER_ARRAY_NODE: &str = r"
const i64Hit = () => [1, 2, 3].indexOf(2);
const i64Miss = () => [1, 2, 3].indexOf(7);
const i64First = () => [5, 6].indexOf(5);
const i64Duplicate = () => [3, 4, 3].indexOf(3);
const u8Hit = () => [10, 20, 30].indexOf(30);
const u8Miss = () => [10, 20, 30].indexOf(11);
const u8From = () => [10, 20, 30, 20].indexOf(20, 2);
const u8FractionalFrom = () => [10, 20, 30, 20].indexOf(20, 1.5);
console.log(i64Hit());
console.log(i64Miss());
console.log(i64First());
console.log(i64Duplicate());
console.log(u8Hit());
console.log(u8Miss());
console.log(u8From());
console.log(u8FractionalFrom());
";

#[test]
fn integer_element_arrays_match_node() {
    let body = prints(&[
        "rd66_idxint::i64Hit(&ctx)",
        "rd66_idxint::i64Miss(&ctx)",
        "rd66_idxint::i64First(&ctx)",
        "rd66_idxint::i64Duplicate(&ctx)",
        "rd66_idxint::u8Hit(&ctx)",
        "rd66_idxint::u8Miss(&ctx)",
        "rd66_idxint::u8From(&ctx)",
        "rd66_idxint::u8FractionalFrom(&ctx)",
    ]);
    assert_crate_matches_node(
        "integer_array",
        "rd66_idxint",
        INTEGER_ARRAY_SOURCE,
        &body,
        INTEGER_ARRAY_NODE,
    );
}

const STRING_ARRAY_SOURCE: &str = r#"
export function hit(): number { const xs: string[] = ["a", "b", "c"]; return xs.indexOf("b"); }
export function miss(): number { const xs: string[] = ["a", "b"]; return xs.indexOf("z"); }
export function first(): number { const xs: string[] = ["a", "b"]; return xs.indexOf("a"); }
export function duplicate(): number { const xs: string[] = ["a", "b", "a"]; return xs.indexOf("a"); }
export function from(): number { const xs: string[] = ["a", "b", "a"]; return xs.indexOf("a", 1); }
export function variable(): number { const xs: string[] = ["x", "y"]; const v: string = "y"; return xs.indexOf(v); }
export function emptyNeedle(): number { const xs: string[] = ["a", ""]; return xs.indexOf(""); }
"#;

const STRING_ARRAY_NODE: &str = r#"
const hit = () => ["a", "b", "c"].indexOf("b");
const miss = () => ["a", "b"].indexOf("z");
const first = () => ["a", "b"].indexOf("a");
const duplicate = () => ["a", "b", "a"].indexOf("a");
const from = () => ["a", "b", "a"].indexOf("a", 1);
const variable = () => { const xs = ["x", "y"]; const v = "y"; return xs.indexOf(v); };
const emptyNeedle = () => ["a", ""].indexOf("");
console.log(hit());
console.log(miss());
console.log(first());
console.log(duplicate());
console.log(from());
console.log(variable());
console.log(emptyNeedle());
"#;

#[test]
fn string_element_arrays_match_node() {
    let body = prints(&[
        "rd66_idxstr::hit(&ctx)",
        "rd66_idxstr::miss(&ctx)",
        "rd66_idxstr::first(&ctx)",
        "rd66_idxstr::duplicate(&ctx)",
        "rd66_idxstr::from(&ctx)",
        "rd66_idxstr::variable(&ctx)",
        "rd66_idxstr::emptyNeedle(&ctx)",
    ]);
    assert_crate_matches_node(
        "string_array",
        "rd66_idxstr",
        STRING_ARRAY_SOURCE,
        &body,
        STRING_ARRAY_NODE,
    );
}

const OPTIONAL_ARRAY_SOURCE: &str = r"
export function undefinedHit(): number { const xs: (number | undefined)[] = [1, undefined, 3]; return xs.indexOf(undefined); }
export function undefinedMiss(): number { const xs: (number | undefined)[] = [1, 2, 3]; return xs.indexOf(undefined); }
export function numberHit(): number { const xs: (number | undefined)[] = [1, undefined, 3]; return xs.indexOf(3); }
export function numberMiss(): number { const xs: (number | undefined)[] = [1, undefined, 3]; return xs.indexOf(2); }
export function allUndefined(): number { const xs: (number | undefined)[] = [undefined, undefined]; return xs.indexOf(undefined); }
export function parameterised(xs: (number | undefined)[], v: number): number { return xs.indexOf(v); }
export function parameterisedUndefined(xs: (number | undefined)[]): number { return xs.indexOf(undefined); }
";

const OPTIONAL_ARRAY_NODE: &str = r"
const undefinedHit = () => [1, undefined, 3].indexOf(undefined);
const undefinedMiss = () => [1, 2, 3].indexOf(undefined);
const numberHit = () => [1, undefined, 3].indexOf(3);
const numberMiss = () => [1, undefined, 3].indexOf(2);
const allUndefined = () => [undefined, undefined].indexOf(undefined);
const parameterised = (xs, v) => xs.indexOf(v);
const parameterisedUndefined = (xs) => xs.indexOf(undefined);
console.log(undefinedHit());
console.log(undefinedMiss());
console.log(numberHit());
console.log(numberMiss());
console.log(allUndefined());
console.log(parameterised([1, undefined, 3], 3));
console.log(parameterisedUndefined([1, undefined, 3]));
";

#[test]
fn optional_element_arrays_match_node() {
    let mut body = String::new();
    let _ = writeln!(
        body,
        "    let xs = ts_aot_runtime::Array::new(&ctx, \
         ts_aot_runtime::bumpalo::collections::Vec::from_iter_in(\
         [Some(1.0f64), None, Some(3.0)], &bump));"
    );
    let _ = write!(
        body,
        "{}",
        prints(&[
            "rd66_idxopt::undefinedHit(&ctx)",
            "rd66_idxopt::undefinedMiss(&ctx)",
            "rd66_idxopt::numberHit(&ctx)",
            "rd66_idxopt::numberMiss(&ctx)",
            "rd66_idxopt::allUndefined(&ctx)",
            "rd66_idxopt::parameterised(&ctx, xs, 3.0)",
            "rd66_idxopt::parameterisedUndefined(&ctx, xs)",
        ])
    );
    assert_crate_matches_node(
        "optional_array",
        "rd66_idxopt",
        OPTIONAL_ARRAY_SOURCE,
        &body,
        OPTIONAL_ARRAY_NODE,
    );
}

const FROM_INDEX_SOURCE: &str = r"
export function fromIndex(xs: number[], from: number): number { return xs.indexOf(6, from); }
export function emptyNeedleBeyond(xs: number[], from: number): number { return xs.indexOf(6, from); }
";

const FROM_INDEX_NODE: &str = r"
const fromIndex = (xs, from) => xs.indexOf(6, from);
const values = [1, -1, -9, 1.5, NaN, Infinity, -Infinity, 100, 0, -5.5];
for (const from of values) { console.log(fromIndex([5, 6, 7, 6], from)); }
console.log(fromIndex([5, 6, 7, 6], -4));
console.log(fromIndex([5, 6, 7, 6], 3));
";

#[test]
fn from_index_variants_match_node() {
    let mut body = String::new();
    let _ = writeln!(
        body,
        "    let xs = ts_aot_runtime::Array::new(&ctx, \
         ts_aot_runtime::bumpalo::collections::Vec::from_iter_in([5.0f64, 6.0, 7.0, 6.0], &bump));"
    );
    let _ = writeln!(
        body,
        "    let froms = [1.0f64, -1.0, -9.0, 1.5, f64::NAN, f64::INFINITY, f64::NEG_INFINITY, \
         100.0, 0.0, -5.5];"
    );
    let _ = writeln!(body, "    for from in froms {{");
    let _ = writeln!(
        body,
        "        println!(\"{{}}\", rd66_idxfrom::fromIndex(&ctx, xs, from));"
    );
    let _ = writeln!(body, "    }}");
    let _ = writeln!(
        body,
        "    println!(\"{{}}\", rd66_idxfrom::fromIndex(&ctx, xs, -4.0));"
    );
    let _ = writeln!(
        body,
        "    println!(\"{{}}\", rd66_idxfrom::fromIndex(&ctx, xs, 3.0));"
    );
    assert_crate_matches_node(
        "from_index",
        "rd66_idxfrom",
        FROM_INDEX_SOURCE,
        &body,
        FROM_INDEX_NODE,
    );
}

const STRICT_EQUALITY_SOURCE: &str = r"
export function nanNeedle(): number { const xs: number[] = [1, NaN, 3]; return xs.indexOf(NaN); }
export function nanOnly(): number { const xs: number[] = [NaN]; return xs.indexOf(NaN); }
export function nanMiss(): number { const xs: number[] = [1, 2, 3]; return xs.indexOf(NaN); }
export function negativeZeroNeedle(): number { const xs: number[] = [0, 1]; return xs.indexOf(-0); }
export function negativeZeroElement(): number { const xs: number[] = [-0, 1]; return xs.indexOf(0); }
export function zeroMiss(): number { const xs: number[] = [1, 2]; return xs.indexOf(0); }
export function undefinedInOptional(): number { const xs: (number | undefined)[] = [1, undefined]; return xs.indexOf(undefined); }
export function zeroInOptional(): number { const xs: (number | undefined)[] = [0, undefined]; return xs.indexOf(-0); }
";

const STRICT_EQUALITY_NODE: &str = r"
const nanNeedle = () => [1, NaN, 3].indexOf(NaN);
const nanOnly = () => [NaN].indexOf(NaN);
const nanMiss = () => [1, 2, 3].indexOf(NaN);
const negativeZeroNeedle = () => [0, 1].indexOf(-0);
const negativeZeroElement = () => [-0, 1].indexOf(0);
const zeroMiss = () => [1, 2].indexOf(0);
const undefinedInOptional = () => [1, undefined].indexOf(undefined);
const zeroInOptional = () => [0, undefined].indexOf(-0);
console.log(nanNeedle());
console.log(nanOnly());
console.log(nanMiss());
console.log(negativeZeroNeedle());
console.log(negativeZeroElement());
console.log(zeroMiss());
console.log(undefinedInOptional());
console.log(zeroInOptional());
";

#[test]
fn strict_equality_needles_match_node() {
    let body = prints(&[
        "rd66_idxeq::nanNeedle(&ctx)",
        "rd66_idxeq::nanOnly(&ctx)",
        "rd66_idxeq::nanMiss(&ctx)",
        "rd66_idxeq::negativeZeroNeedle(&ctx)",
        "rd66_idxeq::negativeZeroElement(&ctx)",
        "rd66_idxeq::zeroMiss(&ctx)",
        "rd66_idxeq::undefinedInOptional(&ctx)",
        "rd66_idxeq::zeroInOptional(&ctx)",
    ]);
    assert_crate_matches_node(
        "strict_equality",
        "rd66_idxeq",
        STRICT_EQUALITY_SOURCE,
        &body,
        STRICT_EQUALITY_NODE,
    );
}

const ORDER_SOURCE: &str = r"
let order: number = 0;
function pick(): number[] { order = order * 10 + 1; return [7, 8, 9]; }
function needle(): number { order = order * 10 + 2; return 8; }
export function receiverFirst(): number {
    order = 0;
    const hit: number = pick().indexOf(needle());
    return hit * 1000 + order;
}
export function receiverBeforeNestedNeedle(): number {
    order = 0;
    const inner: number[] = [7, 8, 9];
    const hit: number = pick().indexOf(inner.indexOf(needle()));
    return hit * 1000 + order;
}
export function receiverBeforeNestedFrom(): number {
    order = 0;
    const inner: number[] = [7, 8, 9];
    const hit: number = pick().indexOf(needle(), inner.indexOf(1));
    return hit * 1000 + order;
}
let cursor: number = 0;
export function needleAssignment(): number {
    cursor = 0;
    const xs: number[] = [4, 5, 6];
    const hit: number = xs.indexOf(xs[cursor++] = 6);
    return hit * 100 + cursor;
}
let cursorTwo: number = 0;
export function receiverAfterNeedle(): number {
    cursorTwo = 0;
    const xs: number[] = [4, 5, 6];
    const hit: number = xs.indexOf(xs[cursorTwo++] = 4);
    return hit * 100 + cursorTwo;
}
export function receiverSnapshot(): number {
    order = 0;
    const hit: number = pick().indexOf(1);
    return hit * 1000 + order;
}
";

const ORDER_NODE: &str = r"
let order = 0;
const pick = () => { order = order * 10 + 1; return [7, 8, 9]; };
const needle = () => { order = order * 10 + 2; return 8; };
const receiverFirst = () => { order = 0; const hit = pick().indexOf(needle()); return hit * 1000 + order; };
const receiverBeforeNestedNeedle = () => { order = 0; const inner = [7, 8, 9]; const hit = pick().indexOf(inner.indexOf(needle())); return hit * 1000 + order; };
const receiverBeforeNestedFrom = () => { order = 0; const inner = [7, 8, 9]; const hit = pick().indexOf(needle(), inner.indexOf(1)); return hit * 1000 + order; };
let cursor = 0;
const needleAssignment = () => { cursor = 0; const xs = [4, 5, 6]; const hit = xs.indexOf(xs[cursor++] = 6); return hit * 100 + cursor; };
let cursorTwo = 0;
const receiverAfterNeedle = () => { cursorTwo = 0; const xs = [4, 5, 6]; const hit = xs.indexOf(xs[cursorTwo++] = 4); return hit * 100 + cursorTwo; };
const receiverSnapshot = () => { order = 0; const hit = pick().indexOf(1); return hit * 1000 + order; };
console.log(receiverFirst());
console.log(receiverBeforeNestedNeedle());
console.log(receiverBeforeNestedFrom());
console.log(needleAssignment());
console.log(receiverAfterNeedle());
console.log(receiverSnapshot());
";

#[test]
fn evaluation_order_and_needle_side_effects_match_node() {
    let body = prints(&[
        "rd66_idxord::receiverFirst(&ctx)",
        "rd66_idxord::receiverBeforeNestedNeedle(&ctx)",
        "rd66_idxord::receiverBeforeNestedFrom(&ctx)",
        "rd66_idxord::needleAssignment(&ctx)",
        "rd66_idxord::receiverAfterNeedle(&ctx)",
        "rd66_idxord::receiverSnapshot(&ctx)",
    ]);
    assert_crate_matches_node(
        "evaluation_order",
        "rd66_idxord",
        ORDER_SOURCE,
        &body,
        ORDER_NODE,
    );
}

const NESTED_SOURCE: &str = r"
function identity(xs: number[]): number[] { return xs; }
function key(): number { return 3; }
export function nested(): number { return identity([1, 2, 3]).indexOf(key()); }
export function inLoop(xs: number[]): number {
    let total: number = 0;
    for (let k: number = 0; k < 4; k = k + 1) {
        total = total * 10 + xs.indexOf(k);
    }
    return total;
}
function find(xs: number[], v: number): number { return xs.indexOf(v); }
export function inCallback(): number {
    const ys = Array.from([1, 2, 3], (v: number): number => find([7, 8, 9], v));
    return ys[0] * 100 + ys[1] * 10 + ys[2];
}
export function inLoopWithFrom(xs: number[]): number {
    let total: number = 0;
    for (let k: number = 0; k < 3; k = k + 1) {
        total = total * 10 + xs.indexOf(2, k);
    }
    return total;
}
";

const NESTED_NODE: &str = r"
const identity = (xs) => xs;
const key = () => 3;
const nested = () => identity([1, 2, 3]).indexOf(key());
const inLoop = (xs) => { let total = 0; for (let k = 0; k < 4; k = k + 1) { total = total * 10 + xs.indexOf(k); } return total; };
const find = (xs, v) => xs.indexOf(v);
const inCallback = () => { const ys = Array.from([1, 2, 3], (v) => find([7, 8, 9], v)); return ys[0] * 100 + ys[1] * 10 + ys[2]; };
const inLoopWithFrom = (xs) => { let total = 0; for (let k = 0; k < 3; k = k + 1) { total = total * 10 + xs.indexOf(2, k); } return total; };
console.log(nested());
console.log(inLoop([1, 2, 3]));
console.log(inCallback());
console.log(inLoopWithFrom([1, 2, 3]));
";

#[test]
fn nested_and_looped_index_of_matches_node() {
    let mut body = String::new();
    let _ = writeln!(
        body,
        "    let xs = ts_aot_runtime::Array::new(&ctx, \
         ts_aot_runtime::bumpalo::collections::Vec::from_iter_in([1.0f64, 2.0, 3.0], &bump));"
    );
    let _ = write!(
        body,
        "{}",
        prints(&[
            "rd66_idxloop::nested(&ctx)",
            "rd66_idxloop::inLoop(&ctx, xs)",
            "rd66_idxloop::inCallback(&ctx)",
            "rd66_idxloop::inLoopWithFrom(&ctx, xs)",
        ])
    );
    assert_crate_matches_node(
        "nested_and_looped",
        "rd66_idxloop",
        NESTED_SOURCE,
        &body,
        NESTED_NODE,
    );
}

#[test]
fn a_generated_crate_with_array_index_of_builds() {
    let rust = rust_of(
        "export function f(): number { const xs: number[] = [1, 2]; return xs.indexOf(2); }",
    );
    check_generated_crate("rd66_idxbuild", &rust);
}

#[test]
fn the_emitted_crate_calls_the_runtime_helper_by_name() {
    let rust = rust_of(
        "export function f(): number { const xs: number[] = [1, 2]; return xs.indexOf(2); }",
    );
    assert!(
        rust.contains("__ts_aot_array_index_of"),
        "Array.prototype.indexOf must lower to the runtime helper `__ts_aot_array_index_of`; \
         got:\n{rust}"
    );
}
