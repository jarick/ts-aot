use std::sync::atomic::{AtomicU64, Ordering};

use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};
use ts_aot_test_support::run_generated_crate;

static NODE_COUNTER: AtomicU64 = AtomicU64::new(0);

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

fn node_number(label: &str, source: &str) -> f64 {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_cr_f_{}_{}_{}",
        std::process::id(),
        label,
        counter
    ));
    std::fs::create_dir(&dir).expect("create the node fixture directory exclusively");
    let file = dir.join("fixture.ts");
    std::fs::write(&file, format!("{source}\nconsole.log(String(got()));\n"))
        .expect("write the node fixture");
    let output = std::process::Command::new("node")
        .arg("--experimental-strip-types")
        .arg(&file)
        .output()
        .expect("run node --experimental-strip-types");
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        output.status.success(),
        "{label}: node --experimental-strip-types must run the fixture;\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let printed = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    printed.parse::<f64>().unwrap_or_else(|_| {
        panic!("{label}: node must print a number for `got()`; got {printed:?}")
    })
}

fn generated_main(package: &str, expected: f64) -> String {
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\n\
         struct NoHost;\nimpl Host for NoHost {{}}\n\n\
         fn main() {{\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    \
         assert_eq!({package}::got(&ctx), {expected:?});\n}}\n"
    )
}

fn assert_matches_node(label: &str, source: &str, expected: f64) {
    assert_eq!(
        node_number(label, source),
        expected,
        "{label}: node --experimental-strip-types must print {expected}"
    );
    let out = compile(source);
    assert!(
        !out.has_errors(),
        "{label}: the AOT compiler must accept this source; got {:?}",
        out.diagnostics
    );
    let rust = out.rust_source.expect("an accepted source must emit rust");
    let _ = run_generated_crate(label, &rust, &generated_main(label, expected));
}

const FINALLY_CONTINUE_OVERRIDES_TRY_BREAK: &str = "function f(): number { \
     let n: number = 0; while (true) { try { break; } finally { n = n + 1; if (n < 3) continue; } } \
     return n; } export function got(): number { return f(); }";

const FOR_FINALLY_CONTINUE_OVERRIDES_TRY_BREAK: &str = "function f(): number { \
     let n: number = 0; for (;;) { try { break; } finally { n = n + 1; if (n < 3) continue; } } \
     return n; } export function got(): number { return f(); }";

const CONDITIONAL_FINALLY_CONTINUE_TAKEN: &str = "function f(c: boolean): number { \
     let n: number = 0; while (true) { try { break; } finally { n = n + 1; if (c && n < 3) continue; } } \
     return n; } export function got(): number { return f(true); }";

const CONDITIONAL_FINALLY_CONTINUE_SKIPPED: &str = "function f(c: boolean): number { \
     let n: number = 0; while (true) { try { break; } finally { n = n + 1; if (c && n < 3) continue; } } \
     return n; } export function got(): number { return f(false); }";

const FINALLY_BREAK_OVERRIDES_TRY_CONTINUE: &str = "function f(): number { \
     let n: number = 0; while (true) { try { continue; } finally { n = n + 1; break; } } \
     return n; } export function got(): number { return f(); }";

const FINALLY_CONTINUE_THEN_BREAK: &str = "function f(): number { \
     let n: number = 0; while (true) { try { continue; } finally { n = n + 1; if (n >= 3) break; } } \
     return n; } export function got(): number { return f(); }";

const EMPTY_FINALLY_KEEPS_TRY_BREAK: &str = "function f(): number { \
     let n: number = 0; while (true) { n = n + 1; try { break; } finally { } } \
     return n; } export function got(): number { return f(); }";

#[test]
fn a_continue_in_a_finally_discards_the_try_break() {
    assert_matches_node(
        "cr_f_finally_continue_overrides_break",
        FINALLY_CONTINUE_OVERRIDES_TRY_BREAK,
        3.0,
    );
    assert_matches_node(
        "cr_f_for_finally_continue_overrides_break",
        FOR_FINALLY_CONTINUE_OVERRIDES_TRY_BREAK,
        3.0,
    );
    assert_matches_node(
        "cr_f_conditional_finally_continue_taken",
        CONDITIONAL_FINALLY_CONTINUE_TAKEN,
        3.0,
    );
    assert_matches_node(
        "cr_f_conditional_finally_continue_skipped",
        CONDITIONAL_FINALLY_CONTINUE_SKIPPED,
        1.0,
    );
}

#[test]
fn a_finally_break_still_overrides_a_try_continue() {
    assert_matches_node(
        "cr_f_finally_break_overrides_continue",
        FINALLY_BREAK_OVERRIDES_TRY_CONTINUE,
        1.0,
    );
    assert_matches_node(
        "cr_f_finally_continue_then_break",
        FINALLY_CONTINUE_THEN_BREAK,
        3.0,
    );
    assert_matches_node(
        "cr_f_empty_finally_keeps_break",
        EMPTY_FINALLY_KEEPS_TRY_BREAK,
        1.0,
    );
}

#[test]
fn a_null_assertion_to_a_nullable_optional_parameter_stays_accepted() {
    const SOURCE: &str = "function take(x?: number | null): number { return x ?? 1; } \
         export function got(): number { return take(null as number | null); }";
    assert_matches_node("cr_f_nullable_optional_parameter", SOURCE, 1.0);
}

#[test]
fn a_null_assertion_to_a_required_number_parameter_stays_refused() {
    const SOURCE: &str = "function take(x: number): number { return x; } \
         export function got(): number { return take(null as number); }";
    let out = compile(SOURCE);
    let diagnostic = out
        .diagnostics
        .errors()
        .find(|diagnostic| diagnostic.code.as_str() == "P0018")
        .unwrap_or_else(|| {
            panic!(
                "a null assertion to a required number parameter must stay refused; got {:?}",
                out.diagnostics
            )
        });
    assert!(
        diagnostic
            .message
            .contains("is asserted to a type that cannot hold"),
        "the refusal must explain that the assertion is erased and the nullish value stays; got: {}",
        diagnostic.message
    );
    assert!(
        out.rust_source.is_none(),
        "a refused source must not emit rust; got:\n{}",
        out.rust_source.unwrap_or_default()
    );
}

#[test]
fn a_labeled_break_is_refused_with_its_label() {
    const SOURCE: &str = "function f(x: number): number { outer: while (true) { \
         switch (x) { case 1: break outer; default: return 12; } } return 1; } \
         export function got(): number { return f(1); }";
    assert_eq!(
        node_number("cr_f_labeled_break_node", SOURCE),
        1.0,
        "node must run the labeled break and print 1"
    );
    let out = compile(SOURCE);
    let diagnostic = out
        .diagnostics
        .errors()
        .find(|diagnostic| {
            diagnostic.code.as_str() == "E0500"
                && diagnostic.message.contains("labeled `break outer`")
        })
        .unwrap_or_else(|| {
            panic!(
                "a labeled break must be refused with a diagnostic naming the label; got {:?}",
                out.diagnostics
            )
        });
    assert!(
        diagnostic.message.contains("outer"),
        "the diagnostic must name the label; got: {}",
        diagnostic.message
    );
    assert!(
        out.rust_source.is_none(),
        "a refused labeled break must not emit rust; got:\n{}",
        out.rust_source.unwrap_or_default()
    );
}

#[test]
fn a_labeled_continue_is_refused_with_its_label() {
    const SOURCE: &str = "function f(): number { let n: number = 0; outer: while (n < 3) { \
         n = n + 1; while (true) { continue outer; } } return n; } \
         export function got(): number { return f(); }";
    assert_eq!(
        node_number("cr_f_labeled_continue_node", SOURCE),
        3.0,
        "node must run the labeled continue and print 3"
    );
    let out = compile(SOURCE);
    let diagnostic = out
        .diagnostics
        .errors()
        .find(|diagnostic| {
            diagnostic.code.as_str() == "E0500"
                && diagnostic.message.contains("labeled `continue outer`")
        })
        .unwrap_or_else(|| {
            panic!(
                "a labeled continue must be refused with a diagnostic naming the label; got {:?}",
                out.diagnostics
            )
        });
    assert!(
        diagnostic.message.contains("outer"),
        "the diagnostic must name the label; got: {}",
        diagnostic.message
    );
    assert!(
        out.rust_source.is_none(),
        "a refused labeled continue must not emit rust; got:\n{}",
        out.rust_source.unwrap_or_default()
    );
}
