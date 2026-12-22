use std::fmt::Write;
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

fn emitted(source: &str) -> String {
    let out = compile(source);
    assert!(
        !out.has_errors(),
        "the source must compile through the full pipeline; got {:?}",
        out.diagnostics
    );
    out.rust_source
        .expect("emit-crate must populate rust_source")
}

fn compact(rust: &str) -> String {
    rust.chars().filter(|c| !c.is_whitespace()).collect()
}

fn preamble(body: &str) -> String {
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\nstruct NoHost;\nimpl Host for NoHost {{}}\n\n\
         fn main() {{\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n{body}}}\n"
    )
}

fn run_prints(package: &str, rust: &str, calls: &[&str]) -> String {
    let mut body = String::new();
    for call in calls {
        let _ = writeln!(body, "    println!(\"{{}}\", {call});");
    }
    run_generated_crate(package, rust, &preamble(&body))
}

fn node_fixture(label: &str, source: &str, prints: &str) -> std::process::Output {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_rd70_node_{}_{}_{}",
        std::process::id(),
        label,
        counter
    ));
    std::fs::create_dir_all(&dir).expect("create the node fixture directory");
    let _directory = NodeFixtureDirectory(dir.clone());
    let file = dir.join("fixture.ts");
    std::fs::write(&file, format!("{source}\n{prints}")).expect("write the node fixture");
    std::process::Command::new("node")
        .arg("--experimental-strip-types")
        .arg(&file)
        .output()
        .expect("run node --experimental-strip-types")
}

fn node_prints(label: &str, source: &str, prints: &str) -> String {
    let output = node_fixture(label, source, prints);
    assert!(
        output.status.success(),
        "{label}: node --experimental-strip-types must run the fixture;\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

const OPTIONAL_ARRAY_ITERAND: &str = r"
export function present(): number {
    const xs: number[] | undefined = [1, 2, 3];
    let n = 0;
    for (const x of xs) { n = n + x; }
    return n;
}

export function absentCaught(): number {
    const xs: number[] | undefined = undefined;
    try {
        for (const x of xs) { }
        return 0;
    } catch (e) {
        return 42;
    }
}
";

#[test]
fn an_absent_optional_array_iterand_throws_exactly_where_node_throws() {
    let node = node_prints(
        "for_of_optional",
        OPTIONAL_ARRAY_ITERAND,
        "console.log(present());\nconsole.log(absentCaught());",
    );
    let rust = emitted(OPTIONAL_ARRAY_ITERAND);
    let aot = run_prints(
        "rd70_for_of_optional",
        &rust,
        &[
            "rd70_for_of_optional::present(&ctx)",
            "rd70_for_of_optional::absentCaught(&ctx)",
        ],
    );
    assert_eq!(
        aot.trim(),
        node,
        "node prints {node:?} for these sources, so the generated crate must too: a present \
         optional array iterates its elements and an absent one throws a catchable TypeError \
         instead of silently skipping the loop; rust:\n{rust}"
    );
    assert!(
        compact(&rust).contains("__ts_aot_throw(\"TypeError:xsisnotiterable\".to_owned())"),
        "the absent arm must raise a TypeError naming the iterable, not fall through; rust:\n{rust}"
    );
}

#[test]
fn an_uncaught_absent_optional_array_aborts_with_the_node_type_error() {
    let source = r"
export function f(): number {
    const xs: number[] | undefined = undefined;
    let n = 0;
    for (const x of xs) { n = n + x; }
    return n;
}
";
    let node = node_fixture("for_of_uncaught", source, "console.log(f());");
    let node_stderr = String::from_utf8_lossy(&node.stderr);
    assert!(
        !node.status.success(),
        "node must reject an uncaught `for...of` over undefined; stdout:\n{}",
        String::from_utf8_lossy(&node.stdout)
    );
    assert!(
        node_stderr.contains("TypeError: xs is not iterable"),
        "node must report its TypeError for the refused iteration; stderr:\n{node_stderr}"
    );
    let rust = emitted(source);
    let output = run_generated_crate_output(
        "rd70_for_of_uncaught",
        &rust,
        &preamble("    println!(\"{}\", rd70_for_of_uncaught::f(&ctx));\n"),
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success(),
        "the generated crate must abort like node instead of printing a wrong value; \
         stderr:\n{stderr}"
    );
    assert!(
        stderr.contains("TypeError: xs is not iterable"),
        "the generated crate must report node's TypeError naming the iterable; \
         stderr:\n{stderr}"
    );
}

const REPRESENTABLE_NULLABLE: &str = r"
type MaybeNumber = number | null;

export function named(x: number | null): number { return x ?? 7; }
export function optional(x: number | undefined): number { return x ?? 7; }
export function both(x: number | null | undefined): number { return x ?? 7; }
export function aliased(x: MaybeNumber): number { return x ?? 7; }
export function bareNull(): number { const x: null = null; return x === null ? 1 : 0; }
export function bareUndefined(): number { const x: undefined = undefined; return x === undefined ? 1 : 0; }
";

#[test]
fn representable_nullish_annotations_keep_running_like_node() {
    let prints = "console.log(named(5));\nconsole.log(named(null));\nconsole.log(optional(5));\n\
                  console.log(optional(undefined));\nconsole.log(both(null));\nconsole.log(both(5));\n\
                  console.log(aliased(5));\nconsole.log(aliased(null));\nconsole.log(bareNull());\n\
                  console.log(bareUndefined());";
    let node = node_prints("nullable_shapes", REPRESENTABLE_NULLABLE, prints);
    let out = compile(REPRESENTABLE_NULLABLE);
    assert!(
        !out.has_errors(),
        "representable nullable annotations must keep compiling; got {:?}",
        out.diagnostics
    );
    let rust = out
        .rust_source
        .expect("emit-crate must populate rust_source");
    let aot = run_prints(
        "rd70_nullable_shapes",
        &rust,
        &[
            "rd70_nullable_shapes::named(&ctx, ::core::option::Option::Some(5.0))",
            "rd70_nullable_shapes::named(&ctx, ::core::option::Option::None)",
            "rd70_nullable_shapes::optional(&ctx, ::core::option::Option::Some(5.0))",
            "rd70_nullable_shapes::optional(&ctx, ::core::option::Option::None)",
            "rd70_nullable_shapes::both(&ctx, ::core::option::Option::None)",
            "rd70_nullable_shapes::both(&ctx, ::core::option::Option::Some(5.0))",
            "rd70_nullable_shapes::aliased(&ctx, ::core::option::Option::Some(5.0))",
            "rd70_nullable_shapes::aliased(&ctx, ::core::option::Option::None)",
            "rd70_nullable_shapes::bareNull(&ctx)",
            "rd70_nullable_shapes::bareUndefined(&ctx)",
        ],
    );
    assert_eq!(
        aot.trim(),
        node,
        "node prints {node:?} for these sources, so the generated crate must too; rust:\n{rust}"
    );
}

const ALIAS_DECLARATION: &str = "type NU = undefined | null;\n";
const ALIAS_WITH_USE: &str = "type NU = undefined | null;\n\
     export function f(x: NU): number { return 1; }\n";
const ALIAS_USED_THRICE: &str = "type NU = undefined | null;\n\
     export function f(x: NU): number { return 1; }\n\
     export function g(y: NU): number { return 2; }\n\
     export function h(): NU { return null; }\n";
const BARE_NULLISH_ANNOTATION: &str =
    "export function f(x: null | undefined): number { return 1; }\n";
const NAMESPACE_ALIAS: &str = "namespace N {\n\
     export type NU = undefined | null;\n\
     export function f(x: NU): number { return 1; }\n\
     }\n\
     export function g(x: N.NU): number { return 2; }\n";

fn nullish_only_errors<'a>(source: &'a str, out: &'a DriverOutput) -> Vec<&'a str> {
    out.diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.code.as_str() == "E0401")
        .map(|diagnostic| &source[diagnostic.span.start as usize..diagnostic.span.end as usize])
        .collect()
}

#[test]
fn a_nullish_only_alias_is_reported_once_at_its_declaration() {
    for (label, source, site) in [
        ("declaration", ALIAS_DECLARATION, "undefined"),
        ("use", ALIAS_WITH_USE, "undefined"),
        ("three uses", ALIAS_USED_THRICE, "undefined"),
        ("bare annotation", BARE_NULLISH_ANNOTATION, "null"),
        ("namespace alias", NAMESPACE_ALIAS, "undefined"),
    ] {
        let out = compile(source);
        assert!(
            out.has_errors(),
            "{label}: a nullish-only union must stay a hard error; got {:?}",
            out.diagnostics
        );
        let sites = nullish_only_errors(source, &out);
        assert_eq!(
            sites,
            vec![site],
            "{label}: a union of only `null` and `undefined` must be reported exactly once, at \
             the declaration the user wrote ({site:?}); got {:?}",
            out.diagnostics
        );
        let diagnostic = out
            .diagnostics
            .iter()
            .find(|diagnostic| diagnostic.code.as_str() == "E0401")
            .expect("the single E0401 must exist");
        assert!(
            diagnostic.message.contains("`null` and `undefined`"),
            "{label}: the diagnostic message must stay unchanged; got {:?}",
            diagnostic.message
        );
        assert!(
            out.rust_source.is_none(),
            "{label}: a refused source must not emit a crate"
        );
    }
}
