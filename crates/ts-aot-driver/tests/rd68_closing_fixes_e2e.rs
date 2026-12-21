use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};
use ts_aot_test_support::run_generated_crate;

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
        "export function f(): number { const xs: number[] | undefined = undefined; let n = 0; \
         for (const x of xs) { n = n + x; } return n; }",
    );
    assert_eq!(
        run_prints(
            "rd68_opt_for_of_none",
            &rust,
            "rd68_opt_for_of_none::f(&ctx)"
        )
        .trim(),
        "0",
        "an absent optional array must skip the loop; got:\n{rust}"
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
    for source in [
        "export function f(x: number | null): number { return x ?? 0; }",
        "export function f(x: string | undefined): number { const s: string = x ?? \"\"; return s.length; }",
        "export function f(x: number | null | undefined): number { return x ?? 0; }",
    ] {
        emitted("nullable union", source);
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
    let rust = emitted(
        "string indexOf fromIndex",
        "export function f(): number { return \"abcabc\".indexOf(\"b\", 9223372036854775808); }",
    );
    assert!(
        rust.contains("9223372036854776000.0"),
        "an out-of-range string fromIndex must be a float literal; got:\n{rust}"
    );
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
}
