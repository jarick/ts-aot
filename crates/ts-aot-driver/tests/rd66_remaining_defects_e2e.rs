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
        "the source must compile through the full pipeline; got {:?}",
        out.diagnostics
    );
    out.rust_source
        .expect("emit-crate must populate rust_source")
}

fn node_lines(label: &str, script: &str) -> Vec<String> {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_rd66b_{}_{}_{}",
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

const STRING_INDEX_OF_SOURCE: &str = r#"
export function noFrom(): number { const s: string = "abc"; return s.indexOf("b"); }
export function withFrom(): number { const s: string = "abc"; return s.indexOf("b", 1); }
export function hit(): number { const s: string = "abcabc"; return s.indexOf("bc"); }
export function miss(): number { const s: string = "abc"; return s.indexOf("z"); }
export function negativeFrom(): number { const s: string = "abcabc"; return s.indexOf("b", -1); }
export function negativeBeyondFrom(): number { const s: string = "abcabc"; return s.indexOf("b", -20); }
export function fractionalFrom(): number { const s: string = "abcabc"; return s.indexOf("b", 1.5); }
export function nanFrom(): number { const s: string = "abcabc"; return s.indexOf("b", NaN); }
export function infinityFrom(): number { const s: string = "abcabc"; return s.indexOf("b", Infinity); }
export function negativeInfinityFrom(): number { const s: string = "abcabc"; return s.indexOf("b", -Infinity); }
export function beyondFrom(): number { const s: string = "abcabc"; return s.indexOf("b", 100); }
export function emptyNeedle(): number { const s: string = "abc"; return s.indexOf(""); }
export function emptyNeedleBeyond(): number { const s: string = "abc"; return s.indexOf("", 100); }
export function emptyBoth(): number { const s: string = ""; return s.indexOf(""); }
export function emptyHaystack(): number { const s: string = ""; return s.indexOf("a"); }
export function variableReceiver(): number { const s: string = "hello"; const v: string = "l"; return s.indexOf(v); }
export function inferredLocal(): number { const s: string = "abc"; const n = s.indexOf("b"); return n; }
export function arrayElementInferred(): number { const s: string = "abc"; const xs = [s.indexOf("b")]; return xs[0]; }
export function inferredCharAt(): string { const s: string = "abc"; const t = s.charAt(1); return t; }
export function parameterised(s: string, from: number): number { return s.indexOf("b", from); }
"#;

const STRING_INDEX_OF_NODE: &str = r#"
const noFrom = () => "abc".indexOf("b");
const withFrom = () => "abc".indexOf("b", 1);
const hit = () => "abcabc".indexOf("bc");
const miss = () => "abc".indexOf("z");
const negativeFrom = () => "abcabc".indexOf("b", -1);
const negativeBeyondFrom = () => "abcabc".indexOf("b", -20);
const fractionalFrom = () => "abcabc".indexOf("b", 1.5);
const nanFrom = () => "abcabc".indexOf("b", NaN);
const infinityFrom = () => "abcabc".indexOf("b", Infinity);
const negativeInfinityFrom = () => "abcabc".indexOf("b", -Infinity);
const beyondFrom = () => "abcabc".indexOf("b", 100);
const emptyNeedle = () => "abc".indexOf("");
const emptyNeedleBeyond = () => "abc".indexOf("", 100);
const emptyBoth = () => "".indexOf("");
const emptyHaystack = () => "".indexOf("a");
const variableReceiver = () => { const s = "hello"; const v = "l"; return s.indexOf(v); };
const inferredLocal = () => { const s = "abc"; const n = s.indexOf("b"); return n; };
const arrayElementInferred = () => { const s = "abc"; const xs = [s.indexOf("b")]; return xs[0]; };
const inferredCharAt = () => { const s = "abc"; const t = s.charAt(1); return t; };
const parameterised = (s, from) => s.indexOf("b", from);
console.log(noFrom());
console.log(withFrom());
console.log(hit());
console.log(miss());
console.log(negativeFrom());
console.log(negativeBeyondFrom());
console.log(fractionalFrom());
console.log(nanFrom());
console.log(infinityFrom());
console.log(negativeInfinityFrom());
console.log(beyondFrom());
console.log(emptyNeedle());
console.log(emptyNeedleBeyond());
console.log(emptyBoth());
console.log(emptyHaystack());
console.log(variableReceiver());
console.log(inferredLocal());
console.log(arrayElementInferred());
console.log(inferredCharAt());
console.log(parameterised("abcabc", 2));
console.log(parameterised("abcabc", -1));
console.log(parameterised("abcabc", 1.5));
"#;

#[test]
fn string_prototype_index_of_matches_node() {
    let body = prints(&[
        "rd66_str::noFrom(&ctx)",
        "rd66_str::withFrom(&ctx)",
        "rd66_str::hit(&ctx)",
        "rd66_str::miss(&ctx)",
        "rd66_str::negativeFrom(&ctx)",
        "rd66_str::negativeBeyondFrom(&ctx)",
        "rd66_str::fractionalFrom(&ctx)",
        "rd66_str::nanFrom(&ctx)",
        "rd66_str::infinityFrom(&ctx)",
        "rd66_str::negativeInfinityFrom(&ctx)",
        "rd66_str::beyondFrom(&ctx)",
        "rd66_str::emptyNeedle(&ctx)",
        "rd66_str::emptyNeedleBeyond(&ctx)",
        "rd66_str::emptyBoth(&ctx)",
        "rd66_str::emptyHaystack(&ctx)",
        "rd66_str::variableReceiver(&ctx)",
        "rd66_str::inferredLocal(&ctx)",
        "rd66_str::arrayElementInferred(&ctx)",
        "rd66_str::inferredCharAt(&ctx).to_std_string_lossy()",
        "rd66_str::parameterised(&ctx, ts_aot_runtime::JsString::from(\"abcabc\"), 2.0)",
        "rd66_str::parameterised(&ctx, ts_aot_runtime::JsString::from(\"abcabc\"), -1.0)",
        "rd66_str::parameterised(&ctx, ts_aot_runtime::JsString::from(\"abcabc\"), 1.5)",
    ]);
    assert_crate_matches_node(
        "string_index_of",
        "rd66_str",
        STRING_INDEX_OF_SOURCE,
        &body,
        STRING_INDEX_OF_NODE,
    );
}

#[test]
fn string_index_of_is_typed_as_a_number_and_builds() {
    let rust = rust_of(
        "export function f(): number { const s: string = \"abc\"; return s.indexOf(\"b\"); }",
    );
    assert!(
        rust.contains("__ts_aot_string_index_of"),
        "String.prototype.indexOf must lower to `__ts_aot_string_index_of`; got:\n{rust}"
    );
    assert!(
        !rust.contains(": () = __ts_aot_string_index_of"),
        "the indexOf result must be typed as a number, not `()`; got:\n{rust}"
    );
    assert!(
        rust.contains("(0) as i64"),
        "the default fromIndex must reach the runtime as an integer literal; got:\n{rust}"
    );
    assert!(
        !rust.contains("0.0"),
        "the default fromIndex must not be a floating-point literal; got:\n{rust}"
    );
    assert!(
        rust.contains(") as i64"),
        "the fromIndex argument must be an integer; got:\n{rust}"
    );
    let call = rust
        .split("__ts_aot_string_index_of")
        .nth(1)
        .expect("the emitted crate must call the runtime helper");
    assert!(
        !call.contains("0.0"),
        "the default fromIndex must not be a floating-point literal; got:\n{rust}"
    );
    let aot = aot_lines(
        "rd66_str_typing",
        &rust,
        &prints(&["rd66_str_typing::f(&ctx)"]),
    );
    assert_eq!(
        aot,
        vec!["1".to_owned()],
        "the generated crate must build and print what node prints for `\"abc\".indexOf(\"b\")`"
    );
}

const OPTIONAL_ARRAY_FROM_SOURCE: &str = r"
export function refused(ys: number[] | undefined): number { const zs = Array.from(ys); return zs[0]; }
";

#[test]
fn array_from_optional_source_is_refused_by_name() {
    let out = compile(OPTIONAL_ARRAY_FROM_SOURCE);
    let codes: Vec<&str> = out
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.as_str())
        .collect();
    assert!(
        codes.contains(&"E0406"),
        "Array.from on an optional array must be refused with E0406; got {codes:?}"
    );
    let joined = out
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.message.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        joined.contains("possibly-undefined"),
        "the diagnostic must name the optional source; got:\n{joined}"
    );
    assert!(
        !joined.contains("a number, a boolean"),
        "the diagnostic must not fall back to the generic source list; got:\n{joined}"
    );
    assert!(
        out.rust_source.is_none(),
        "a refused source must not emit rust"
    );
}

const OPTIONAL_ARRAY_FROM_NARROWED_SOURCE: &str = r"
export function asserted(ys: number[] | undefined): number { const zs = Array.from(ys!); return zs.length * 10 + zs[0]; }
export function guarded(ys: number[] | undefined): number {
    if (ys !== undefined) { const zs = Array.from(ys); return zs.length * 10 + zs[0]; }
    return -1;
}
export function stringAsserted(s: string | undefined): number { const zs = Array.from(s!); return zs.length; }
";

const OPTIONAL_ARRAY_FROM_NARROWED_NODE: &str = r#"
const asserted = (ys) => { const zs = Array.from(ys); return zs.length * 10 + zs[0]; };
const guarded = (ys) => { if (ys !== undefined) { const zs = Array.from(ys); return zs.length * 10 + zs[0]; } return -1; };
const stringAsserted = (s) => Array.from(s).length;
console.log(asserted([5, 6]));
console.log(guarded([5, 6]));
console.log(guarded(undefined));
console.log(stringAsserted("ab"));
"#;

#[test]
fn array_from_narrowed_optional_matches_node() {
    let mut body = String::new();
    let _ = writeln!(
        body,
        "    let xs = ts_aot_runtime::Array::new(&ctx, \
         ts_aot_runtime::bumpalo::collections::Vec::from_iter_in([5.0f64, 6.0], &bump));"
    );
    let _ = writeln!(
        body,
        "    let none: Option<ts_aot_runtime::Array<'_, f64>> = None;"
    );
    let _ = write!(
        body,
        "{}",
        prints(&[
            "rd66_fromopt::asserted(&ctx, Some(xs))",
            "rd66_fromopt::guarded(&ctx, Some(xs))",
            "rd66_fromopt::guarded(&ctx, none)",
            "rd66_fromopt::stringAsserted(&ctx, Some(ts_aot_runtime::JsString::from(\"ab\")))",
        ])
    );
    assert_crate_matches_node(
        "array_from_narrowed_optional",
        "rd66_fromopt",
        OPTIONAL_ARRAY_FROM_NARROWED_SOURCE,
        &body,
        OPTIONAL_ARRAY_FROM_NARROWED_NODE,
    );
}

const TERNARY_STRUCT_SOURCE: &str = r"
namespace N { export interface I { v: number; } export function area(x: I): number { return x.v * 2; } }
export function annotated(c: boolean): number { const p: N.I = c ? { v: 1 } : { v: 2 }; return N.area(p); }
export function argument(c: boolean): number { return N.area(c ? { v: 1 } : { v: 2 }); }
export function alreadyTyped(c: boolean): number { const p: N.I = c ? { v: 1 } : { v: 2 }; const q: N.I = c ? p : { v: 5 }; return N.area(q); }
export function plainBranches(c: boolean): number { return c ? 1 : 2; }
class C { v: number = 0; constructor(v: number) { this.v = v; } }
export function classTernary(c: boolean): number { const p: C = c ? new C(1) : new C(2); return p.v; }
export function coalesced(m: N.I | undefined): number { const p: N.I = m ?? { v: 7 }; return N.area(p); }
export function logicalOr(m: N.I | undefined): number { const p: N.I = m || { v: 9 }; return N.area(p); }
";

const TERNARY_STRUCT_NODE: &str = r"
const area = (x) => x.v * 2;
const annotated = (c) => { const p = c ? { v: 1 } : { v: 2 }; return area(p); };
const argument = (c) => area(c ? { v: 1 } : { v: 2 });
const alreadyTyped = (c) => { const p = c ? { v: 1 } : { v: 2 }; const q = c ? p : { v: 5 }; return area(q); };
const plainBranches = (c) => c ? 1 : 2;
class C { constructor(v) { this.v = v; } }
const classTernary = (c) => { const p = c ? new C(1) : new C(2); return p.v; };
const coalesced = (m) => { const p = m ?? { v: 7 }; return area(p); };
const logicalOr = (m) => { const p = m || { v: 9 }; return area(p); };
for (const c of [true, false]) {
  console.log(annotated(c));
  console.log(argument(c));
  console.log(alreadyTyped(c));
  console.log(plainBranches(c));
  console.log(classTernary(c));
}
for (const m of [{ v: 3 }, undefined]) {
  console.log(coalesced(m));
  console.log(logicalOr(m));
}
";

#[test]
fn ternary_struct_branches_match_node() {
    let mut body = String::new();
    let _ = writeln!(body, "    let some = Some(rd66_tern::N__I {{");
    let _ = writeln!(
        body,
        "        v: ::std::rc::Rc::new(::core::cell::RefCell::new(3.0)),"
    );
    let _ = writeln!(body, "        __ts_aot_identity: ::std::rc::Rc::new(()),");
    let _ = writeln!(body, "    }});");
    let _ = writeln!(body, "    let none: Option<rd66_tern::N__I> = None;");
    let _ = writeln!(body, "    for c in [true, false] {{");
    let _ = write!(
        body,
        "{}",
        prints(&[
            "rd66_tern::annotated(&ctx, c)",
            "rd66_tern::argument(&ctx, c)",
            "rd66_tern::alreadyTyped(&ctx, c)",
            "rd66_tern::plainBranches(&ctx, c)",
            "rd66_tern::classTernary(&ctx, c)",
        ])
        .replace("    println!", "        println!")
    );
    let _ = writeln!(body, "    }}");
    let _ = writeln!(body, "    for m in [some, none] {{");
    let _ = write!(
        body,
        "{}",
        prints(&[
            "rd66_tern::coalesced(&ctx, m.clone())",
            "rd66_tern::logicalOr(&ctx, m)",
        ])
        .replace("    println!", "        println!")
    );
    let _ = writeln!(body, "    }}");
    assert_crate_matches_node(
        "ternary_struct",
        "rd66_tern",
        TERNARY_STRUCT_SOURCE,
        &body,
        TERNARY_STRUCT_NODE,
    );
}

const ARRAY_FROM_STRING_MAPPED_SOURCE: &str = r#"
export function closureMapper(): number { const a = Array.from("ab", (c: string) => c.length); return a.length * 100 + a[0] * 10 + a[1]; }
export function nonBmp(): number { const a = Array.from("\u{1F600}x", (c: string) => c.length); return a.length * 100 + a[0] * 10 + a[1]; }
function double(x: string, i: number): number { return x.length + i; }
export function globalMapper(): number { const a = Array.from("abc", double); return a.length * 1000 + a[0] * 100 + a[1] * 10 + a[2]; }
export function emptySource(): number { const a = Array.from("", (c: string) => c.length); return a.length; }
export function indexedMapper(): number { const a = Array.from("abc", (c: string, i: number): number => c.length + i); return a[2]; }
export function arraySource(): number { const a = Array.from([1, 2, 3], (v: number): number => v * 2); return a.length * 100 + a[0]; }
"#;

const ARRAY_FROM_STRING_MAPPED_NODE: &str = r#"
const closureMapper = () => { const a = Array.from("ab", (c) => c.length); return a.length * 100 + a[0] * 10 + a[1]; };
const nonBmp = () => { const a = Array.from("\u{1F600}x", (c) => c.length); return a.length * 100 + a[0] * 10 + a[1]; };
const double = (x, i) => x.length + i;
const globalMapper = () => { const a = Array.from("abc", double); return a.length * 1000 + a[0] * 100 + a[1] * 10 + a[2]; };
const emptySource = () => Array.from("", (c) => c.length).length;
const indexedMapper = () => { const a = Array.from("abc", (c, i) => c.length + i); return a[2]; };
const arraySource = () => { const a = Array.from([1, 2, 3], (v) => v * 2); return a.length * 100 + a[0]; };
console.log(closureMapper());
console.log(nonBmp());
console.log(globalMapper());
console.log(emptySource());
console.log(indexedMapper());
console.log(arraySource());
"#;

#[test]
fn array_from_string_with_mapper_matches_node() {
    let body = prints(&[
        "rd66_frommap::closureMapper(&ctx)",
        "rd66_frommap::nonBmp(&ctx)",
        "rd66_frommap::globalMapper(&ctx)",
        "rd66_frommap::emptySource(&ctx)",
        "rd66_frommap::indexedMapper(&ctx)",
        "rd66_frommap::arraySource(&ctx)",
    ]);
    assert_crate_matches_node(
        "array_from_string_mapped",
        "rd66_frommap",
        ARRAY_FROM_STRING_MAPPED_SOURCE,
        &body,
        ARRAY_FROM_STRING_MAPPED_NODE,
    );
}

#[test]
fn array_from_string_with_mapper_routes_through_the_string_source() {
    let rust = rust_of(
        "export function f(): number { const a = Array.from(\"ab\", (c: string) => c.length); return a[0]; }",
    );
    assert!(
        rust.contains("__ts_aot_array_from_string"),
        "a mapped string source must be materialized through `__ts_aot_array_from_string`; \
         got:\n{rust}"
    );
    assert!(
        rust.contains("__ts_aot_array_from_mapped"),
        "the mapper must still run through `__ts_aot_array_from_mapped`; got:\n{rust}"
    );
}
