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

fn node_lines(label: &str, script: &str) -> Vec<String> {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_rd65_{}_{}_{}",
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

fn assert_refused_with(label: &str, source: &str, code: &str, needle: &str) {
    let out = compile(source);
    let codes: Vec<&str> = out
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.as_str())
        .collect();
    assert!(
        codes.contains(&code),
        "{label}: expected a {code} diagnostic; got {codes:?}"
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
        "{label}: a refused source must not emit rust"
    );
}

const INTERFACE_POSITIONS_SOURCE: &str = r"
namespace N {
    export interface I { v: number; }
    export function f(c: I): number { return c.v; }
    export function box<T>(x: T): number { return 1; }
    export function arr(xs: I[]): number { return xs.length; }
}
export function got1(): number { const c = { v: 5 }; return N.f(c); }
export function got2(): number { return N.box<N.I>({ v: 3 }); }
export function got3(): number { return N.arr([{ v: 2 }]); }
export function got4(): number { const c: N.I = { v: 7 }; return N.f(c) + N.arr([c]); }
";

const INTERFACE_POSITIONS_JS: &str = r"
var N;
(function (N) {
    function f(c) { return c.v; }
    N.f = f;
    function box(x) { return 1; }
    N.box = box;
    function arr(xs) { return xs.length; }
    N.arr = arr;
})(N || (N = {}));
function got1() { const c = { v: 5 }; return N.f(c); }
function got2() { return N.box({ v: 3 }); }
function got3() { return N.arr([{ v: 2 }]); }
function got4() { const c = { v: 7 }; return N.f(c) + N.arr([c]); }
console.log(String(got1()));
console.log(String(got2()));
console.log(String(got3()));
console.log(String(got4()));
";

#[test]
fn namespace_interface_flows_in_every_argument_position() {
    let calls = ["got1", "got2", "got3", "got4"];
    let expected = node_lines("rd65_interface_positions", INTERFACE_POSITIONS_JS);
    assert_eq!(
        expected,
        vec!["5", "1", "1", "8"],
        "node must evaluate the JavaScript that these interfaces lower to; an interface is \
         erased, so only the object literals and the namespace functions remain"
    );
    let rust = rust_of(INTERFACE_POSITIONS_SOURCE);
    let flat: String = rust.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        flat.contains("letc:N__I="),
        "an inferred object literal passed to a namespaced interface parameter must be typed by \
         that interface; got:\n{rust}"
    );
    assert!(
        flat.contains("__ts_aot_array_create::<N__I>"),
        "an array literal of object literals passed to a namespaced interface array parameter \
         must be typed by that interface; got:\n{rust}"
    );
    assert!(
        !flat.contains("ObjectLit"),
        "no synthetic object-literal struct may remain once the interface type flows; got:\n{rust}"
    );
    assert_eq!(
        aot_lines(
            "rd65_interface_positions",
            &rust,
            &numeric_prints("rd65_interface_positions", &calls)
        ),
        expected,
        "an inferred literal, an inline literal in a generic namespaced call, an array element \
         and a declared local must all reach the interface the callee declares"
    );
}

const GENERIC_ARRAY_SOURCE: &str = r"
namespace N {
    export function id<T>(x: T): T { return x; }
    export function first<T>(xs: T[]): T { return xs[0]; }
}
export function got1(): number { return N.first<number>([2]); }
export function got2(): number { return N.id<number>(1) + N.first<number>([2]); }
";

const GENERIC_ARRAY_JS: &str = r"
var N;
(function (N) {
    function id(x) { return x; }
    N.id = id;
    function first(xs) { return xs[0]; }
    N.first = first;
})(N || (N = {}));
function got1() { return N.first([2]); }
function got2() { return N.id(1) + N.first([2]); }
console.log(String(got1()));
console.log(String(got2()));
";

#[test]
fn namespaced_generic_array_argument_matches_node() {
    let calls = ["got1", "got2"];
    let expected = node_lines("rd65_generic_array", GENERIC_ARRAY_JS);
    assert_eq!(
        expected,
        vec!["2", "3"],
        "node must evaluate the JavaScript that these namespaces lower to"
    );
    let rust = rust_of(GENERIC_ARRAY_SOURCE);
    let flat: String = rust.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        flat.contains("Array<'a,f64>=__ts_aot_array_create::<f64>"),
        "the array literal at a namespaced generic call must carry the element type the explicit \
         type argument names; got:\n{rust}"
    );
    assert!(
        !flat.contains("Array<'a,()>"),
        "no element type may stay unresolved at a namespaced generic call; got:\n{rust}"
    );
    assert_eq!(
        aot_lines(
            "rd65_generic_array",
            &rust,
            &numeric_prints("rd65_generic_array", &calls)
        ),
        expected,
        "the monomorphised callee and the call-site array literal must agree on the element type"
    );
}

const WIDENING_SOURCE: &str = r"
let widened = 1;
widened = 2.5;
let untouched = 1;
let declared: i64 = 1;
declared = 2.5;
const frozen = 1;
let fromCall = 1;
function half(): number { return 2.5; }
fromCall = half();
export function gotWidened(): number { return widened; }
export function gotUntouched(): number { return untouched; }
export function gotDeclared(): number { return declared; }
export function gotFrozen(): number { return frozen; }
export function gotFromCall(): number { return fromCall; }
namespace N {
    export let counted = 1;
    export let pinned: i64 = 1;
    export function bump(): number { counted = counted + 1.5; return counted; }
    export function pin(): number { pinned = pinned + 1.5; return pinned; }
}
export function gotCounted(): number { return N.bump(); }
export function gotPinned(): number { return N.pin(); }
";

const WIDENING_JS: &str = r"
var widened = 1;
widened = 2.5;
var untouched = 1;
var declared = 1;
declared = 2.5;
const frozen = 1;
var fromCall = 1;
function half() { return 2.5; }
fromCall = half();
function gotWidened() { return widened; }
function gotUntouched() { return untouched; }
function gotDeclared() { return declared; }
function gotFrozen() { return frozen; }
function gotFromCall() { return fromCall; }
var N;
(function (N) {
    N.counted = 1;
    N.pinned = 1;
    function bump() { N.counted = N.counted + 1.5; return N.counted; }
    N.bump = bump;
    function pin() { N.pinned = N.pinned + 1.5; return N.pinned; }
    N.pin = pin;
})(N || (N = {}));
function gotCounted() { return N.bump(); }
function gotPinned() { return N.pin(); }
console.log(String(gotWidened()));
console.log(String(gotUntouched()));
console.log(String(gotFrozen()));
console.log(String(gotFromCall()));
console.log(String(gotCounted()));
";

#[test]
fn a_module_level_let_reassigned_to_a_float_is_widened_like_a_local() {
    let expected = node_lines("rd65_widening", WIDENING_JS);
    assert_eq!(
        expected,
        vec!["2.5", "1", "1", "2.5", "2.5"],
        "node must evaluate the JavaScript counterpart"
    );
    let rust = rust_of(WIDENING_SOURCE);
    let flat: String = rust.chars().filter(|c| !c.is_whitespace()).collect();
    for name in ["widened", "fromCall", "N__counted"] {
        assert!(
            flat.contains(&format!("staticmut{name}:f64")),
            "`{name}` is declared without a type annotation and reassigned to a float, so it must \
             widen to f64; got:\n{rust}"
        );
    }
    for name in ["untouched", "frozen"] {
        assert!(
            flat.contains(&format!("static{name}:i64"))
                && !flat.contains(&format!("staticmut{name}")),
            "`{name}` is never reassigned to a float, so it must stay an integer; got:\n{rust}"
        );
    }
    for name in ["declared", "N__pinned"] {
        assert!(
            flat.contains(&format!("staticmut{name}:i64")),
            "`{name}` carries an explicit integer annotation, so the declared type must win; \
             got:\n{rust}"
        );
    }
    let mut body = String::new();
    let _ = writeln!(
        body,
        "    rd65_widening::__ts_aot_dispatch_ts_aot_tla_main(&ctx, &[]);"
    );
    for call in [
        "gotWidened",
        "gotUntouched",
        "gotFrozen",
        "gotFromCall",
        "gotCounted",
    ] {
        let _ = writeln!(body, "    println!(\"{{}}\", rd65_widening::{call}(&ctx));");
    }
    let stdout = run_generated_crate("rd65_widening", &rust, &preamble(&body));
    let printed: Vec<String> = stdout.lines().map(|line| line.trim().to_owned()).collect();
    assert_eq!(
        printed, expected,
        "a widened module-level place must print the node value once __tla_main has run"
    );
}

#[test]
fn a_declared_module_level_place_keeps_its_integer_dialect() {
    let rust = rust_of(WIDENING_SOURCE);
    let flat: String = rust.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        flat.contains("letmut__tmp") && flat.contains("2.5asi64"),
        "a declared integer place stores a float through the documented truncating conversion; \
         got:\n{rust}"
    );
    let mut body = String::new();
    let _ = writeln!(
        body,
        "    rd65_widening_declared::__ts_aot_dispatch_ts_aot_tla_main(&ctx, &[]);"
    );
    let _ = writeln!(
        body,
        "    println!(\"{{}}\", rd65_widening_declared::gotDeclared(&ctx));"
    );
    let _ = writeln!(
        body,
        "    println!(\"{{}}\", rd65_widening_declared::gotPinned(&ctx));"
    );
    let stdout = run_generated_crate("rd65_widening_declared", &rust, &preamble(&body));
    let printed: Vec<String> = stdout.lines().map(|line| line.trim().to_owned()).collect();
    assert_eq!(
        printed,
        vec!["2", "2"],
        "`i64` is an explicit annotation, so the value truncates instead of widening"
    );
}

const ARRAY_FROM_SOURCE: &str = r#"
export function gotLiteral(): number { const b: string[] = Array.from("abc"); return b.length; }
export function gotInferred(): number { const b = Array.from("abc"); return b.length; }
export function gotArray(): number { const b: number[] = Array.from([1, 2]); return b.length; }
export function gotVariable(): number { const s = "abcd"; const b = Array.from(s); return b.length; }
"#;

const ARRAY_FROM_JS: &str = r#"
function gotLiteral() { const b = Array.from("abc"); return b.length; }
function gotInferred() { const b = Array.from("abc"); return b.length; }
function gotArray() { const b = Array.from([1, 2]); return b.length; }
function gotVariable() { const s = "abcd"; const b = Array.from(s); return b.length; }
console.log(String(gotLiteral()));
console.log(String(gotInferred()));
console.log(String(gotArray()));
console.log(String(gotVariable()));
"#;

#[test]
fn array_from_element_type_matches_node() {
    let calls = ["gotLiteral", "gotInferred", "gotArray", "gotVariable"];
    let expected = node_lines("rd65_array_from", ARRAY_FROM_JS);
    assert_eq!(
        expected,
        vec!["3", "3", "2", "4"],
        "node must evaluate the JavaScript counterpart"
    );
    let rust = rust_of(ARRAY_FROM_SOURCE);
    let flat: String = rust.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        flat.contains("JsString<'a>>=__ts_aot_array_from_string"),
        "`Array.from(<string>)` must carry the element type its source implies; got:\n{rust}"
    );
    assert!(
        !flat.contains("Array<'a,()>"),
        "no `Array.from` result may stay unresolved; got:\n{rust}"
    );
    assert_eq!(
        aot_lines(
            "rd65_array_from",
            &rust,
            &numeric_prints("rd65_array_from", &calls)
        ),
        expected,
        "a string literal, a string local, an array literal and an annotated result must all \
         type their `Array.from` element"
    );
}

#[test]
fn array_from_of_a_non_iterable_source_is_refused() {
    assert_refused_with(
        "Array.from(number)",
        "export function got(): number { const b = Array.from(5); return 1; }",
        "E0406",
        "accepts an array or a string source",
    );
    assert_refused_with(
        "Array.from(number local)",
        "export function got(): number { const n = 5; const b: number[] = Array.from(n); return 1; }",
        "E0406",
        "accepts an array or a string source",
    );
}

#[test]
fn a_namespace_interface_key_the_target_cannot_lower_is_refused() {
    assert_refused_with(
        "numeric interface key",
        "namespace N { export interface I { 1: number; } export function f(x: I): number { return 1; } }\n\
         export function got(): number { return N.f({ 1: 2 }); }",
        "E0300",
        "an `interface` inside a namespace is lowered to the struct its own property signatures \
         describe",
    );
    assert_refused_with(
        "string-literal interface key",
        "namespace N { export interface I { \"a-b\": number; } export function f(x: I): number { return 1; } }\n\
         export function got(): number { return N.f({ \"a-b\": 2 }); }",
        "E0300",
        "an `interface` inside a namespace is lowered to the struct its own property signatures \
         describe",
    );
}
