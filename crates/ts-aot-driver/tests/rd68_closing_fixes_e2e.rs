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

fn preamble(body: &str) -> String {
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\nstruct NoHost;\nimpl Host for NoHost {{}}\n\n\
         fn main() {{\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n{body}}}\n"
    )
}

fn run_prints(package: &str, rust: &str, call: &str) -> String {
    let body = format!("    println!(\"{{}}\", {call});\n");
    run_generated_crate(package, rust, &preamble(&body))
}

fn normalized(rust: &str) -> String {
    rust.chars().filter(|c| !c.is_whitespace()).collect()
}

fn node_output(label: &str, source: &str, prints: &str) -> String {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_rd68_node_{}_{}_{}",
        std::process::id(),
        label,
        counter
    ));
    std::fs::create_dir_all(&dir).expect("create the node fixture directory");
    let _directory = NodeFixtureDirectory(dir.clone());
    let file = dir.join("fixture.ts");
    std::fs::write(&file, format!("{source}\n{prints}")).expect("write the node fixture");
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

fn assert_refused(label: &str, source: &str, code: &str, fragment: &str) {
    let out = compile(source);
    assert!(
        out.has_errors(),
        "{label}: the source must be refused; got {:?}",
        out.diagnostics
    );
    assert!(
        out.diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code.as_str() == code
                && diagnostic.message.contains(fragment)),
        "{label}: expected {code} mentioning {fragment:?}; got {:?}",
        out.diagnostics
    );
    assert!(
        out.rust_source.is_none(),
        "{label}: a refused source must not emit a crate"
    );
}

fn emitted(label: &str, source: &str) -> String {
    let out = compile(source);
    assert!(
        !out.has_errors(),
        "{label}: the source must compile through the full pipeline; got {:?}",
        out.diagnostics
    );
    out.rust_source
        .expect("emit-crate must populate rust_source")
}

const OPTIONAL_STRING_ITERAND: &str = r#"
function maybe(f: boolean): string | undefined { return f ? "abc" : undefined; }
export function count(f: boolean): number { let n = 0; for (const c of maybe(f)) { n = n + 1; } return n; }
"#;

#[test]
fn an_optional_string_iterand_is_refused_instead_of_emitting_a_broken_crate() {
    assert_refused(
        "optional string for-of",
        OPTIONAL_STRING_ITERAND,
        "E0406",
        "for-of",
    );
}

#[test]
fn an_optional_array_iterand_still_iterates() {
    let rust = emitted(
        "optional array for-of",
        "export function f(): number { const xs: number[] | undefined = [1, 2, 3]; let n = 0; \
         for (const x of xs) { n = n + x; } return n; }",
    );
    assert_eq!(
        run_prints("rd68_opt_for_of", &rust, "rd68_opt_for_of::f(&ctx)").trim(),
        "6",
        "a present optional array must iterate all of its elements; got:\n{rust}"
    );
    let rust = emitted(
        "optional string array for-of",
        "export function f(): number { const xs: string[] | undefined = [\"ab\"]; let n = 0; \
         for (const s of xs) { n = n + s.length; } return n; }",
    );
    assert_eq!(
        run_prints("rd68_opt_for_of_str", &rust, "rd68_opt_for_of_str::f(&ctx)").trim(),
        "2",
        "a present optional string array must iterate its elements; got:\n{rust}"
    );
    let rust = emitted(
        "absent optional array for-of",
        "export function f(): number { const xs: number[] | undefined = undefined; try { \
         for (const x of xs) { } return 0; } catch (e) { return 42; } }",
    );
    assert_eq!(
        run_prints(
            "rd68_opt_for_of_none",
            &rust,
            "rd68_opt_for_of_none::f(&ctx)"
        )
        .trim(),
        "42",
        "an absent optional array must throw a catchable TypeError the way node does, not skip \
         the loop; got:\n{rust}"
    );
}

#[test]
fn optional_array_methods_are_refused_by_name() {
    for method in [
        "keys", "values", "entries", "push", "indexOf", "map", "join",
    ] {
        let source = format!(
            "export function f(xs: number[] | undefined): number {{ xs?.{method}(); return 1; }}"
        );
        let out = compile(&source);
        assert!(
            out.has_errors(),
            "`xs?.{method}()` must be refused; got {:?}",
            out.diagnostics
        );
        assert!(
            out.diagnostics.iter().any(|diagnostic| {
                diagnostic.code.as_str() == "E0406"
                    && diagnostic.message.contains("on an optional receiver")
                    && diagnostic.message.contains(method)
            }),
            "`xs?.{method}()` must be refused by a diagnostic naming the method and the \
             optional receiver; got {:?}",
            out.diagnostics
        );
        assert!(
            out.rust_source.is_none(),
            "`xs?.{method}()` must not emit a crate"
        );
    }
}

#[test]
fn a_nullish_only_union_is_refused() {
    for (label, source) in [
        (
            "parameter",
            "export function f(x: null | undefined): number { return 1; }",
        ),
        (
            "let",
            "export function f(): number { const x: null | undefined = null; return 1; }",
        ),
        (
            "alias",
            "type NU = undefined | null; export function f(x: NU): number { return 1; }",
        ),
    ] {
        assert_refused(label, source, "E0401", "null` and `undefined`");
    }
}

#[test]
fn a_nullable_union_with_a_present_type_still_resolves() {
    for (package, source, expected) in [
        (
            "rd68_nullable_number",
            "export function f(x: number | null): number { return x ?? 0; }",
            "0",
        ),
        (
            "rd68_nullable_string",
            "export function f(x: string | undefined): number { const s: string = x ?? \"\"; \
             return s.length; }",
            "0",
        ),
        (
            "rd68_nullable_both",
            "export function f(x: number | null | undefined): number { return x ?? 7; }",
            "7",
        ),
    ] {
        let rust = emitted(package, source);
        let callee = format!("{package}::f(&ctx, ::core::option::Option::None)");
        assert_eq!(
            run_prints(package, &rust, &callee).trim(),
            expected,
            "{package}: the emitted crate must run and print the defaulted value; got:\n{rust}"
        );
    }
}

#[test]
fn a_definite_array_is_not_treated_as_an_optional_receiver() {
    let out = compile(
        "export function f(): number { const xs: number[] = [1, 2, 3]; return xs.indexOf(2); }",
    );
    assert!(
        !out.diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains("on an optional receiver")),
        "a definite array must not be refused as an optional receiver; got {:?}",
        out.diagnostics
    );
    assert!(
        !out.has_errors(),
        "`xs.indexOf(2)` on a definite array must compile; got {:?}",
        out.diagnostics
    );
}

const TERNARY_ITERAND_SOURCE: &str = "
export function f(c: boolean): number {
    const a: number[] | undefined = [1, 2];
    const b: number[] | undefined = [3, 4];
    let n = 0;
    for (const x of (c ? a : b)) { n = n + x; }
    return n;
}
";

const DEFINITE_TERNARY_ITERAND_SOURCE: &str = "
export function f(c: boolean): number {
    const a: number[] = [1, 2];
    const b: number[] = [3, 4];
    let n = 0;
    for (const x of (c ? a : b)) { n = n + x; }
    return n;
}
";

#[test]
fn a_ternary_iterand_widens_the_accumulator_and_matches_node() {
    let expected = node_output(
        "ternary_iterand",
        TERNARY_ITERAND_SOURCE,
        "console.log(\"true=\" + f(true) + \" false=\" + f(false));",
    );
    assert_eq!(expected, "true=3 false=7");
    for (package, source) in [
        ("rd68_ternary_iterand", TERNARY_ITERAND_SOURCE),
        ("rd68_ternary_definite", DEFINITE_TERNARY_ITERAND_SOURCE),
    ] {
        let rust = emitted(package, source);
        let flat = normalized(&rust);
        assert!(
            flat.contains("letmutn:f64=0.0;"),
            "the accumulator must widen to `f64` because the loop item reads through the \
             branches of the ternary as `f64`; got:\n{rust}"
        );
        let body = format!(
            "    println!(\n        \"true={{}} false={{}}\",\n        {package}::f(&ctx, true),\n        \
             {package}::f(&ctx, false)\n    );\n"
        );
        let stdout = run_generated_crate(package, &rust, &preamble(&body));
        assert_eq!(
            stdout.trim(),
            expected,
            "{package}: the generated crate must print what node --experimental-strip-types \
             prints"
        );
    }
}

#[test]
fn a_huge_from_index_reaches_the_runtime_as_a_float_literal() {
    let rust = emitted(
        "array indexOf fromIndex",
        "export function f(): number { const xs: number[] = [5, 6, 7, 6]; \
         return xs.indexOf(6, 9223372036854775808); }",
    );
    assert!(
        rust.contains("9223372036854776000.0") && !rust.contains("__ts_aot_array_integer_element"),
        "an out-of-range array fromIndex must not go through the checked integer conversion; \
         got:\n{rust}"
    );
    check_generated_crate("rd68_huge_from_index", &rust);
    let rust = emitted(
        "string indexOf fromIndex",
        "export function f(): number { return \"abcabc\".indexOf(\"b\", 9223372036854775808); }",
    );
    assert!(
        rust.contains("9223372036854776000.0"),
        "an out-of-range string fromIndex must be a float literal; got:\n{rust}"
    );
    check_generated_crate("rd68_huge_from_index_str", &rust);
}

#[test]
fn an_index_of_from_index_keeps_the_integer_literal_shape() {
    let rust = emitted(
        "default fromIndex",
        "export function f(): number { const s: string = \"abc\"; return s.indexOf(\"b\"); }",
    );
    assert!(
        rust.contains("(0) as i64"),
        "the default fromIndex must stay an integer literal; got:\n{rust}"
    );
    assert!(
        !rust.contains("(0.0) as i64"),
        "the default fromIndex must not become a float literal; got:\n{rust}"
    );
    assert_eq!(
        run_prints(
            "rd68_default_from_index",
            &rust,
            "rd68_default_from_index::f(&ctx)"
        )
        .trim(),
        "1",
        "the default fromIndex must find the needle at index 1; got:\n{rust}"
    );
}

#[test]
fn a_class_field_index_of_releases_the_borrow_before_the_needle() {
    let rust = emitted(
        "class field indexOf",
        "class Box { xs: number[] = [1, 2, 3]; } \
         function setZero(b: Box): number { b.xs[2] = 0; return 3; } \
         export function f(): number { const b = new Box(); return b.xs.indexOf(setZero(b)); }",
    );
    let receiver = rust
        .find("__ts_index_arr")
        .expect("the receiver must be staged in its own binding");
    let needle = rust
        .find("__ts_index_needle")
        .expect("the needle must be staged in its own binding");
    assert!(
        receiver < needle,
        "the receiver must be staged before the needle so the borrow is released; got:\n{rust}"
    );
    assert!(
        rust.contains("borrow ()") || rust.contains("borrow()"),
        "the class-field receiver must read through the field's cell; got:\n{rust}"
    );
    assert_eq!(
        run_prints("rd68_field_index_of", &rust, "rd68_field_index_of::f(&ctx)").trim(),
        "2",
        "`setZero` runs after the receiver is staged, so the receiver is `[1, 2, 3]` and the \
         needle it returns is 0; `indexOf` must find the zero the call wrote at index 2; \
         got:\n{rust}"
    );
}
