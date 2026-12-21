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
        "ts_aot_rd56_{}_{}_{}",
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

const MEMBER_SOURCE: &str = r"
namespace N { export function f(): number { return 1; } export const x = 2; export class C { m(): number { return 3; } } }
export function got(): number { return N.f() + N.x + new N.C().m(); }
namespace A { export namespace B { export function g(): number { return 5; } } }
export function got2(): number { return A.B.g(); }
";

const MEMBER_JS: &str = r"
var N;
(function (N) {
    function f() { return 1; }
    N.f = f;
    N.x = 2;
    class C { m() { return 3; } }
    N.C = C;
})(N || (N = {}));
function got() { return N.f() + N.x + new N.C().m(); }
var A;
(function (A) {
    let B;
    (function (B) {
        function g() { return 5; }
        B.g = g;
    })(B = A.B || (A.B = {}));
})(A || (A = {}));
function got2() { return A.B.g(); }
console.log(String(got()));
console.log(String(got2()));
";

#[test]
fn namespace_members_match_node() {
    let expected = node_lines("rd56_members", MEMBER_JS);
    assert_eq!(
        expected,
        vec!["6", "5"],
        "node must evaluate the JavaScript that a namespace lowers to"
    );
    let rust = rust_of(MEMBER_SOURCE);
    assert_eq!(
        aot_lines(
            "rd56_namespace_members",
            &rust,
            &numeric_prints("rd56_namespace_members", &["got", "got2"])
        ),
        expected,
        "the generated crate must print the node values"
    );
}

const SHAPE_SOURCE: &str = r"
namespace M {
    function hidden(): number { return 7; }
    export function visible(): number { return hidden() + 1; }
}
export function got3(): number { return M.visible(); }
namespace V { export function f(): number { return 4; } export function inc(n: number): number { return n + 1; } export const x = 2; }
namespace P { export function h(): number { return V.f() + V.x; } export function direct(): number { return V.f() * 10; } }
function apply(fn: (a: number) => number, v: number): number { return fn(v); }
export function got4(): number { const g = V.f; return g() + P.h() + P.direct() + apply(V.inc, 10); }
namespace W {
    export const a = 1;
    export let b = 2;
    export const c: number = 3;
    export function sum(): number { return a + b + c; }
}
export function got5(): number { return W.sum() + W.a + W.b; }
namespace Q { export class C { v = 9; m(): number { return this.v; } } export function make(): Q.C { return new Q.C(); } }
export function got6(): number { return Q.make().m() + new Q.C().m(); }
namespace R { export function fact(n: number): number { if (n <= 1) { return 1; } return n * fact(n - 1); } }
export function got7(): number { return R.fact(5); }
";

const SHAPE_JS: &str = r"
var M;
(function (M) {
    function hidden() { return 7; }
    function visible() { return hidden() + 1; }
    M.visible = visible;
})(M || (M = {}));
function got3() { return M.visible(); }
var V;
(function (V) {
    function f() { return 4; }
    V.f = f;
    function inc(n) { return n + 1; }
    V.inc = inc;
    V.x = 2;
})(V || (V = {}));
var P;
(function (P) {
    function h() { return V.f() + V.x; }
    P.h = h;
    function direct() { return V.f() * 10; }
    P.direct = direct;
})(P || (P = {}));
function apply(fn, v) { return fn(v); }
var W;
(function (W) {
    W.a = 1;
    W.b = 2;
    W.c = 3;
    function sum() { return W.a + W.b + W.c; }
    W.sum = sum;
})(W || (W = {}));
function got4() { const g = V.f; return g() + P.h() + P.direct() + apply(V.inc, 10); }
function got5() { return W.sum() + W.a + W.b; }
var Q;
(function (Q) {
    class C { v = 9; m() { return this.v; } }
    Q.C = C;
    function make() { return new C(); }
    Q.make = make;
})(Q || (Q = {}));
function got6() { return Q.make().m() + new Q.C().m(); }
var R;
(function (R) {
    function fact(n) { if (n <= 1) { return 1; } return n * fact(n - 1); }
    R.fact = fact;
})(R || (R = {}));
function got7() { return R.fact(5); }
console.log(String(got3()));
console.log(String(got4()));
console.log(String(got5()));
console.log(String(got6()));
console.log(String(got7()));
";

#[test]
fn namespace_member_shapes_match_node() {
    let calls = ["got3", "got4", "got5", "got6", "got7"];
    let expected = node_lines("rd56_shapes", SHAPE_JS);
    assert_eq!(
        expected,
        vec!["8", "61", "9", "18", "120"],
        "node must evaluate the JavaScript that these namespaces lower to"
    );
    let rust = rust_of(SHAPE_SOURCE);
    assert_eq!(
        aot_lines(
            "rd56_namespace_shapes",
            &rust,
            &numeric_prints("rd56_namespace_shapes", &calls)
        ),
        expected,
        "the generated crate must print the node values"
    );
}

const NESTED_SOURCE: &str = r"
namespace Outer {
    export const base = 10;
    function secret(): number { return 1; }
    export function useSecret(): number { return secret() + base; }
    export namespace Inner {
        export function viaOuter(): number { return base; }
        export function viaName(): number { return Outer.base + Outer.useSecret(); }
        export class Deep { m(): number { return 100; } }
    }
    export class Holder { h(): number { return 5; } }
}
export function gotA(): number {
    const d: Outer.Inner.Deep = new Outer.Inner.Deep();
    return Outer.useSecret() + Outer.Inner.viaOuter() + Outer.Inner.viaName() + d.m() + new Outer.Holder().h();
}
namespace CtxNs { export function id<T>(x: T): T { return x; } }
export function gotD(): number { return CtxNs.id<number>(6); }
";

const NESTED_JS: &str = r"
var Outer;
(function (Outer) {
    Outer.base = 10;
    function secret() { return 1; }
    function useSecret() { return secret() + Outer.base; }
    Outer.useSecret = useSecret;
    let Inner;
    (function (Inner) {
        function viaOuter() { return Outer.base; }
        Inner.viaOuter = viaOuter;
        function viaName() { return Outer.base + Outer.useSecret(); }
        Inner.viaName = viaName;
        class Deep { m() { return 100; } }
        Inner.Deep = Deep;
    })(Inner = Outer.Inner || (Outer.Inner = {}));
    class Holder { h() { return 5; } }
    Outer.Holder = Holder;
})(Outer || (Outer = {}));
function gotA() {
    const d = new Outer.Inner.Deep();
    return Outer.useSecret() + Outer.Inner.viaOuter() + Outer.Inner.viaName() + d.m() + new Outer.Holder().h();
}
var CtxNs;
(function (CtxNs) {
    function id(x) { return x; }
    CtxNs.id = id;
})(CtxNs || (CtxNs = {}));
function gotD() { return CtxNs.id(6); }
console.log(String(gotA()));
console.log(String(gotD()));
";

#[test]
fn nested_namespaces_match_node() {
    let expected = node_lines("rd56_nested", NESTED_JS);
    assert_eq!(
        expected,
        vec!["147", "6"],
        "node must evaluate the JavaScript that these nested namespaces lower to"
    );
    let rust = rust_of(NESTED_SOURCE);
    assert_eq!(
        aot_lines(
            "rd56_nested_namespaces",
            &rust,
            &numeric_prints("rd56_nested_namespaces", &["gotA", "gotD"])
        ),
        expected,
        "the generated crate must print the node values"
    );
}

#[test]
fn namespace_dispatch_table_uses_qualified_keys() {
    let rust = rust_of(MEMBER_SOURCE);
    assert!(
        rust.contains("__ts_aot_dispatch_N_f"),
        "an exported namespace function must get a dispatch wrapper, got:\n{rust}"
    );
    let flat: String = rust.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        flat.contains("(\"N::f\",__ts_aot_dispatch_N_f"),
        "the dispatch table key must be the qualified name, got:\n{rust}"
    );
    assert!(
        flat.contains("(\"A::B::g\",__ts_aot_dispatch_A_B_g"),
        "a nested namespace function must be keyed by its qualified name, got:\n{rust}"
    );
}

#[test]
fn namespace_function_visibility_follows_the_export_keyword() {
    let rust = rust_of(MEMBER_SOURCE);
    assert!(
        rust.contains("pub fn N__f"),
        "an exported namespace function must be `pub`, got:\n{rust}"
    );
    let rust = rust_of(SHAPE_SOURCE);
    assert!(
        rust.contains("fn M__hidden") && !rust.contains("pub fn M__hidden"),
        "a namespace member without `export` must stay private to the crate, got:\n{rust}"
    );
    assert!(
        rust.contains("pub fn M__visible"),
        "the exported member of the same namespace must be `pub`, got:\n{rust}"
    );
}

#[test]
fn non_exported_namespace_member_is_refused_outside() {
    assert_refused_with(
        "unexported member",
        "namespace M { function hidden(): number { return 7; } export function visible(): number { return hidden(); } }\n\
         export function got(): number { return M.hidden(); }",
        "E0300",
        "not an exported member of the namespace",
    );
}

#[test]
fn namespace_used_as_a_value_is_refused() {
    assert_refused_with(
        "namespace as a value",
        "namespace N { export function f(): number { return 1; } }\n\
         export function got(): number { const x = N; return 1; }",
        "E0300",
        "has no runtime value",
    );
}

#[test]
fn nested_namespace_used_as_a_value_is_refused() {
    assert_refused_with(
        "nested namespace as a value",
        "namespace A { export namespace B { export function g(): number { return 1; } } }\n\
         export function got(): number { const x = A.B; return 1; }",
        "E0300",
        "nested namespace",
    );
}

#[test]
fn declare_namespace_is_refused() {
    assert_refused_with(
        "declare namespace",
        "declare namespace D { const y: number; }\nexport function got(): number { return 1; }",
        "E0300",
        "type-only",
    );
}

#[test]
fn local_namespace_is_refused() {
    assert_refused_with(
        "local namespace",
        "export function got(): number { namespace L { export function f(): number { return 1; } } return 1; }",
        "E0300",
        "inside a function body",
    );
}

#[test]
fn declaration_merging_with_a_namespace_is_refused() {
    assert_refused_with(
        "namespace merged with a function",
        "namespace Q { export function f(): number { return 1; } }\n\
         function Q(): number { return 2; }\nexport function got(): number { return 1; }",
        "E0300",
        "declaration merging",
    );
    assert_refused_with(
        "namespace merged with a class",
        "class Q { }\nnamespace Q { export function f(): number { return 1; } }\n\
         export function got(): number { return 1; }",
        "E0300",
        "declaration merging",
    );
    assert_refused_with(
        "namespace merged with an enum",
        "enum E { A }\nnamespace E { export function f(): number { return 1; } }\n\
         export function got(): number { return 1; }",
        "E0300",
        "declaration merging",
    );
    assert_refused_with(
        "namespace merged with another namespace",
        "namespace N { export function f(): number { return 1; } }\n\
         namespace N { export function h(): number { return 2; } }\n\
         export function got(): number { return 1; }",
        "E0300",
        "declaration merging",
    );
}

#[test]
fn statement_inside_a_namespace_body_is_refused() {
    assert_refused_with(
        "statement in namespace body",
        "namespace N { export function f(): number { return 1; } console.log(1); }\n\
         export function got(): number { return 1; }",
        "E0300",
        "a namespace body may hold declarations only",
    );
}

#[test]
fn export_list_inside_a_namespace_is_refused() {
    assert_refused_with(
        "export list in namespace",
        "namespace N { const x = 1; export { x }; }\nexport function got(): number { return 1; }",
        "E0300",
        "`export { ... }` list inside a namespace",
    );
}

#[test]
fn ambient_module_declaration_is_refused() {
    assert_refused_with(
        "ambient module",
        "module \"foo\" { export function f(): number { return 1; } }\n\
         export function got(): number { return 1; }",
        "E0300",
        "ambient module declaration",
    );
}

const MUTABLE_SOURCE: &str = r"
namespace N { export function compute(): number { return 5; } export const y = compute(); export function sum(): number { return y + 1; } }
export function got(): number { return N.sum(); }
namespace M { export let c = 1; export function bump(): number { c = c + 1; return c; } }
export function got8(): number { return M.bump() + M.bump(); }
";

const MUTABLE_JS: &str = r"
var N;
(function (N) {
    function compute() { return 5; }
    N.compute = compute;
    N.y = compute();
    function sum() { return N.y + 1; }
    N.sum = sum;
})(N || (N = {}));
function got() { return N.sum(); }
var M;
(function (M) {
    M.c = 1;
    function bump() { M.c = M.c + 1; return M.c; }
    M.bump = bump;
})(M || (M = {}));
function got8() { return M.bump() + M.bump(); }
console.log(String(got()));
console.log(String(got8()));
";

#[test]
fn namespace_variables_match_node() {
    let expected = node_lines("rd56_mutable", MUTABLE_JS);
    assert_eq!(
        expected,
        vec!["6", "5"],
        "node must evaluate the JavaScript that these namespace variables lower to"
    );
    let rust = rust_of(MUTABLE_SOURCE);
    assert!(
        rust.contains("static mut N__y") && rust.contains("static mut M__c"),
        "a namespace variable that a namespace initializer writes must be a mutable static, got:\n{rust}"
    );
    let mut body = String::new();
    let _ = writeln!(
        body,
        "    rd56_namespace_variables::__ts_aot_dispatch_ts_aot_tla_main(&ctx, &[]);"
    );
    let _ = writeln!(
        body,
        "    println!(\"{{}}\", rd56_namespace_variables::got(&ctx));"
    );
    let _ = writeln!(
        body,
        "    println!(\"{{}}\", rd56_namespace_variables::got8(&ctx));"
    );
    let stdout = run_generated_crate("rd56_namespace_variables", &rust, &preamble(&body));
    let printed: Vec<String> = stdout.lines().map(|line| line.trim().to_owned()).collect();
    assert_eq!(
        printed, expected,
        "the generated crate must print the node values once __tla_main has run"
    );
}

const PLAIN_SOURCE: &str = r"
class C { m(): number { return 1; } }
function plain(): number { return 2; }
enum E { A, B }
namespace N { export class C { m(): number { return 10; } } export function plain(): number { return 20; } }
export function got(): number { return new C().m() + plain() + new N.C().m() + N.plain() + E.B; }
";

const PLAIN_JS: &str = r#"
class C { m() { return 1; } }
function plain() { return 2; }
var E;
(function (E) { E[E["A"] = 0] = "A"; E[E["B"] = 1] = "B"; })(E || (E = {}));
var N;
(function (N) {
    class C { m() { return 10; } }
    N.C = C;
    function plain() { return 20; }
    N.plain = plain;
})(N || (N = {}));
function got() { return new C().m() + plain() + new N.C().m() + N.plain() + E.B; }
console.log(String(got()));
"#;

#[test]
fn plain_declarations_still_resolve_unchanged() {
    let expected = node_lines("rd56_plain", PLAIN_JS);
    assert_eq!(
        expected,
        vec!["34"],
        "node must evaluate the plain JavaScript counterpart"
    );
    let rust = rust_of(PLAIN_SOURCE);
    assert_eq!(
        aot_lines(
            "rd56_plain_declarations",
            &rust,
            &numeric_prints("rd56_plain_declarations", &["got"])
        ),
        expected,
        "a namespace whose member shadows a top-level name must not change the top-level one"
    );
}

const ALIAS_SOURCE: &str = r"
namespace N { export type Num = number; export function f(x: Num): number { return x + 1; } }
export function got1(): number { return N.f(5); }
namespace M { export function g(x: Num): number { return x + 2; } export type Num = number; }
export function got2(): number { return M.g(5); }
namespace P { export type Base = number; export type Num = Base; export function h(x: Num): number { return x + 3; } }
export function got3(): number { return P.h(5); }
namespace Q { type Hidden = number; export function k(x: Hidden): number { return x + 4; } }
export function got4(): number { return Q.k(5); }
export function got5(): number { const v: N.Num = 5; return v + 1; }
namespace Outer { export namespace Inner { export type T = number; export function n(x: T): number { return x * 2; } } }
export function got6(): number { const v: Outer.Inner.T = 21; return Outer.Inner.n(v); }
namespace Box2 { export class Box { w: number = 5; } export type Alias = Box; export function k(c: Alias): number { return c.w; } }
export function got7(): number { return Box2.k(new Box2.Box()); }
namespace L { export type Num = number; export function getnum(): number { const v: Num = 6; return v + 1; } }
export function got8(): number { return L.getnum(); }
";

const ALIAS_JS: &str = r"
var N;
(function (N) {
    function f(x) { return x + 1; }
    N.f = f;
})(N || (N = {}));
function got1() { return N.f(5); }
var M;
(function (M) {
    function g(x) { return x + 2; }
    M.g = g;
})(M || (M = {}));
function got2() { return M.g(5); }
var P;
(function (P) {
    function h(x) { return x + 3; }
    P.h = h;
})(P || (P = {}));
function got3() { return P.h(5); }
var Q;
(function (Q) {
    function k(x) { return x + 4; }
    Q.k = k;
})(Q || (Q = {}));
function got4() { return Q.k(5); }
function got5() { const v = 5; return v + 1; }
var Outer;
(function (Outer) {
    let Inner;
    (function (Inner) {
        function n(x) { return x * 2; }
        Inner.n = n;
    })(Inner = Outer.Inner || (Outer.Inner = {}));
})(Outer || (Outer = {}));
function got6() { const v = 21; return Outer.Inner.n(v); }
var Box2;
(function (Box2) {
    class Box { constructor() { this.w = 5; } }
    Box2.Box = Box;
    function k(c) { return c.w; }
    Box2.k = k;
})(Box2 || (Box2 = {}));
function got7() { return Box2.k(new Box2.Box()); }
var L;
(function (L) {
    function getnum() { const v = 6; return v + 1; }
    L.getnum = getnum;
})(L || (L = {}));
function got8() { return L.getnum(); }
console.log(String(got1()));
console.log(String(got2()));
console.log(String(got3()));
console.log(String(got4()));
console.log(String(got5()));
console.log(String(got6()));
console.log(String(got7()));
console.log(String(got8()));
";

#[test]
fn namespace_type_aliases_resolve_like_a_namespace_class() {
    let calls = [
        "got1", "got2", "got3", "got4", "got5", "got6", "got7", "got8",
    ];
    let expected = node_lines("rd56_alias", ALIAS_JS);
    assert_eq!(
        expected,
        vec!["6", "7", "8", "9", "6", "42", "5", "7"],
        "node must evaluate the JavaScript that these type aliases lower to; a type alias is \
         erased, so only its namespace's runtime members remain"
    );
    let rust = rust_of(ALIAS_SOURCE);
    assert_eq!(
        aot_lines(
            "rd56_namespace_aliases",
            &rust,
            &numeric_prints("rd56_namespace_aliases", &calls)
        ),
        expected,
        "a type alias declared in a namespace must resolve in the namespace, through `N.Num`, \
         through a nested `Outer.Inner.T`, before and after its own declaration, whether or not \
         it is exported, and when it names another namespace member"
    );
}

#[test]
fn a_namespace_alias_that_names_a_class_keeps_the_class_type() {
    let rust = rust_of(ALIAS_SOURCE);
    let flat: String = rust.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        flat.contains("pubfnBox2__k<'a>(__ctx:&ts_aot_runtime::Ctx<'a>,c:Box2__Box)"),
        "the alias `export type Alias = Box` must resolve to the namespace class type, so the \
         parameter is the struct rather than the error type; got:\n{rust}"
    );
}

const INTERFACE_SOURCE: &str = r"
namespace N {
    export interface I { v: number; }
    export function f(c: I): number { return c.v; }
    interface Hidden { v: number; }
    export function g(): number { const c: Hidden = { v: 6 }; return c.v + 1; }
}
export function got1(): number { const c: N.I = { v: 3 }; return N.f(c); }
export function got2(): number { return N.f({ v: 5 }); }
export function got3(): number { return N.g(); }
namespace A { export namespace B { export interface I { v: number; } export function n(x: I): number { return x.v * 2; } } }
export function got4(): number { const v: A.B.I = { v: 21 }; return A.B.n(v); }
export function got5(): number { return A.B.n({ v: 4 }); }
";

const INTERFACE_JS: &str = r"
var N;
(function (N) {
    function f(c) { return c.v; }
    N.f = f;
    function g() { const c = { v: 6 }; return c.v + 1; }
    N.g = g;
})(N || (N = {}));
function got1() { const c = { v: 3 }; return N.f(c); }
function got2() { return N.f({ v: 5 }); }
function got3() { return N.g(); }
var A;
(function (A) {
    let B;
    (function (B) {
        function n(x) { return x.v * 2; }
        B.n = n;
    })(B = A.B || (A.B = {}));
})(A || (A = {}));
function got4() { const v = { v: 21 }; return A.B.n(v); }
function got5() { return A.B.n({ v: 4 }); }
console.log(String(got1()));
console.log(String(got2()));
console.log(String(got3()));
console.log(String(got4()));
console.log(String(got5()));
";

#[test]
fn namespace_interfaces_resolve_where_a_namespace_class_does() {
    let calls = ["got1", "got2", "got3", "got4", "got5"];
    let expected = node_lines("rd56_interface", INTERFACE_JS);
    assert_eq!(
        expected,
        vec!["3", "5", "7", "42", "8"],
        "node must evaluate the JavaScript that these interfaces lower to; an interface is \
         erased, so only the object literals and the namespace functions remain"
    );
    let rust = rust_of(INTERFACE_SOURCE);
    assert_eq!(
        aot_lines(
            "rd56_namespace_interfaces",
            &rust,
            &numeric_prints("rd56_namespace_interfaces", &calls)
        ),
        expected,
        "an interface declared in a namespace must resolve in the namespace, through `N.I`, \
         through a nested `A.B.I`, whether or not it is exported, on a parameter and as the \
         declared type of an object literal, in a call argument position too"
    );
}

#[test]
fn an_interface_member_the_target_cannot_lower_is_refused() {
    assert_refused_with(
        "optional interface property",
        "namespace N { export interface I { v?: number; } export function f(): number { return 1; } }\n\
         export function got(): number { return N.f(); }",
        "E0300",
        "an `interface` inside a namespace is lowered to the struct its own property signatures \
         describe",
    );
    assert_refused_with(
        "interface method signature",
        "namespace N { export interface I { f(): number; } export function g(): number { return 1; } }\n\
         export function got(): number { return N.g(); }",
        "E0300",
        "an `interface` inside a namespace is lowered to the struct its own property signatures \
         describe",
    );
}
