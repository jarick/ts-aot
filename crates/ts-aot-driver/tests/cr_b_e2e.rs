use std::sync::atomic::{AtomicU64, Ordering};

use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};
use ts_aot_test_support::{check_generated_crate, run_generated_crate};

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

fn node_prints(label: &str, source: &str, tail: &str) -> String {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_crb_{}_{}_{}",
        std::process::id(),
        label,
        counter
    ));
    std::fs::create_dir(&dir).expect("create the node fixture directory exclusively");
    let file = dir.join("fixture.ts");
    std::fs::write(&file, format!("{source}\n{tail}\n")).expect("write the node fixture");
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
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn rust_of(label: &str, source: &str) -> String {
    let out = compile(source);
    assert!(
        !out.has_errors(),
        "{label}: the AOT compiler must accept this source; got {:?}",
        out.diagnostics
    );
    out.rust_source
        .expect("emit-rust must populate rust_source")
}

fn compact(rust: &str) -> String {
    rust.chars().filter(|c| !c.is_whitespace()).collect()
}

fn sync_main(package: &str) -> String {
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\n\
         struct NoHost;\nimpl Host for NoHost {{}}\n\n\
         fn main() {{\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    \
         assert_eq!({package}::got(&ctx), 1.0);\n    println!(\"ok\");\n}}\n"
    )
}

fn awaited_main(package: &str, call: &str, expected: &str) -> String {
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\n\
         struct NoHost;\nimpl Host for NoHost {{}}\n\n\
         fn main() {{\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    \
         let promise = ts_aot_runtime::__ts_aot_run_or_poll({package}::{call});\n    \
         assert_eq!(ts_aot_runtime::__ts_aot_await_value::<f64>(&promise), {expected});\n    \
         println!(\"ok\");\n}}\n"
    )
}

fn refusal(label: &str, source: &str) -> String {
    let out = compile(source);
    assert!(
        out.rust_source.is_none(),
        "{label}: a refused source must not emit rust; got {:?}",
        out.rust_source
    );
    out.diagnostics
        .errors()
        .find(|diagnostic| diagnostic.code.as_str() == "P0018")
        .unwrap_or_else(|| panic!("{label}: expected a P0018 error; got {:?}", out.diagnostics))
        .message
        .clone()
}

const LIFTED_VOID_CLOSURE: &str = "
export function got(): number {
  const f = async (): Promise<void> => {};
  f();
  return 1;
}
";

const CAPTURING_VOID_CLOSURE: &str = "
export function got(): number {
  const n = 1;
  const f = async (): Promise<void> => { n; };
  f();
  return 1;
}
";

const LIFTED_ABSENT_CLOSURE: &str = "
export function got(): number {
  const f = async (): Promise<number | undefined> => {};
  f();
  return 1;
}
";

#[test]
fn a_lifted_async_void_closure_resolves_unit_instead_of_panicking() {
    const LABEL: &str = "lifted_void_closure";
    assert_eq!(
        node_prints(LABEL, LIFTED_VOID_CLOSURE, "console.log(String(got()));"),
        "1",
        "{LABEL}: node calls the async arrow and returns 1"
    );
    let rust = rust_of(LABEL, LIFTED_VOID_CLOSURE);
    let norm = compact(&rust);
    assert!(
        norm.contains(
            "Promise<()>{returnts_aot_runtime::__ts_aot_promise_resolve_value::<()>(());}"
        ),
        "{LABEL}: a fallthrough in a `Promise<void>` closure must resolve unit; got:\n{rust}"
    );
    assert!(
        !norm.contains("Promise<()>{unreachable!()"),
        "{LABEL}: calling the closure must not reach `unreachable!()`; got:\n{rust}"
    );
    let stdout = run_generated_crate("crb_lifted_void", &rust, &sync_main("crb_lifted_void"));
    assert!(stdout.contains("ok"), "{LABEL}: got stdout:\n{stdout}");
}

#[test]
fn a_capturing_async_void_closure_resolves_unit_instead_of_panicking() {
    const LABEL: &str = "capturing_void_closure";
    assert_eq!(
        node_prints(LABEL, CAPTURING_VOID_CLOSURE, "console.log(String(got()));"),
        "1",
        "{LABEL}: node calls the capturing async arrow and returns 1"
    );
    let rust = rust_of(LABEL, CAPTURING_VOID_CLOSURE);
    let norm = compact(&rust);
    assert!(
        norm.contains(
            "Promise<()>{returnts_aot_runtime::__ts_aot_promise_resolve_value::<()>(());}"
        ),
        "{LABEL}: a fallthrough in a capturing `Promise<void>` closure must resolve unit; \
         got:\n{rust}"
    );
    assert!(
        !norm.contains("Promise<()>{unreachable!()"),
        "{LABEL}: calling the closure must not reach `unreachable!()`; got:\n{rust}"
    );
    let stdout = run_generated_crate(
        "crb_capturing_void",
        &rust,
        &sync_main("crb_capturing_void"),
    );
    assert!(stdout.contains("ok"), "{LABEL}: got stdout:\n{stdout}");
}

#[test]
fn a_lifted_async_absent_closure_resolves_none_instead_of_panicking() {
    const LABEL: &str = "lifted_absent_closure";
    assert_eq!(
        node_prints(LABEL, LIFTED_ABSENT_CLOSURE, "console.log(String(got()));"),
        "1",
        "{LABEL}: node calls the async arrow and returns 1"
    );
    let rust = rust_of(LABEL, LIFTED_ABSENT_CLOSURE);
    let norm = compact(&rust);
    assert!(
        norm.contains(
            "__ts_aot_promise_resolve_value::<Option<f64>>(::core::option::Option::None)"
        ),
        "{LABEL}: a `Promise<number | undefined>` closure that falls through must resolve \
         `None`; got:\n{rust}"
    );
    assert!(
        !norm.contains("Promise<Option<f64>>{unreachable!()}"),
        "{LABEL}: calling the closure must not reach `unreachable!()`; got:\n{rust}"
    );
    let stdout = run_generated_crate("crb_lifted_absent", &rust, &sync_main("crb_lifted_absent"));
    assert!(stdout.contains("ok"), "{LABEL}: got stdout:\n{stdout}");
}

const AWAITED_VOID_CLOSURE: &str = "
export async function got(): Promise<number> {
  const f = async (): Promise<void> => {};
  await f();
  return 7;
}
";

const VALUE_RETURNING_CLOSURE: &str = "
export async function got(): Promise<number> {
  const f = async (): Promise<number> => { return 5; };
  return await f();
}
";

#[test]
fn awaiting_an_async_void_closure_resolves_unit() {
    const LABEL: &str = "awaited_void_closure";
    assert_eq!(
        node_prints(
            LABEL,
            AWAITED_VOID_CLOSURE,
            "got().then((v) => console.log(String(v)));"
        ),
        "7",
        "{LABEL}: awaiting the async arrow resolves `undefined` and `got` returns 7"
    );
    let rust = rust_of(LABEL, AWAITED_VOID_CLOSURE);
    let stdout = run_generated_crate(
        "crb_awaited_void",
        &rust,
        &awaited_main("crb_awaited_void", "got(&ctx)", "7.0"),
    );
    assert!(stdout.contains("ok"), "{LABEL}: got stdout:\n{stdout}");
}

#[test]
fn a_value_returning_promise_closure_keeps_its_resolved_value() {
    const LABEL: &str = "value_returning_closure";
    assert_eq!(
        node_prints(
            LABEL,
            VALUE_RETURNING_CLOSURE,
            "got().then((v) => console.log(String(v)));"
        ),
        "5",
        "{LABEL}: the closure returns 5 and `got` awaits it"
    );
    let rust = rust_of(LABEL, VALUE_RETURNING_CLOSURE);
    let norm = compact(&rust);
    assert!(
        norm.contains("__ts_aot_promise_resolve_value::<f64>(5.0)"),
        "{LABEL}: a closure that returns a value must still resolve it; got:\n{rust}"
    );
    let stdout = run_generated_crate(
        "crb_value_returning",
        &rust,
        &awaited_main("crb_value_returning", "got(&ctx)", "5.0"),
    );
    assert!(stdout.contains("ok"), "{LABEL}: got stdout:\n{stdout}");
}

const NON_ASYNC_PROMISE_CLOSURE: &str = "
export async function got(): Promise<number> {
  const f = (): Promise<number> => { return Promise.resolve(5); };
  return await f();
}
";

#[test]
fn a_non_async_arrow_returning_a_promise_keeps_its_resolved_value() {
    const LABEL: &str = "non_async_promise_closure";
    assert_eq!(
        node_prints(
            LABEL,
            NON_ASYNC_PROMISE_CLOSURE,
            "got().then((v) => console.log(String(v)));"
        ),
        "5",
        "{LABEL}: the non-async arrow returns a promise resolving 5 and `got` awaits it"
    );
    let rust = rust_of(LABEL, NON_ASYNC_PROMISE_CLOSURE);
    check_generated_crate("crb_non_async_promise", &rust);
    let stdout = run_generated_crate(
        "crb_non_async_promise",
        &rust,
        &awaited_main("crb_non_async_promise", "got(&ctx)", "5.0"),
    );
    assert!(stdout.contains("ok"), "{LABEL}: got stdout:\n{stdout}");
}

const NEGATED_OPTIONAL: &str = "
function f(x: number | undefined): number { return -x; }
export function got(): number { return 1; }
";

const INCREMENTED_OPTIONAL: &str = "
function f(x: number | undefined): number { x++; return 1; }
export function got(): number { return 1; }
";

const PREFIX_INCREMENTED_OPTIONAL: &str = "
function f(x: number | undefined): number { ++x; return 1; }
export function got(): number { return 1; }
";

const POSTFIX_DECREMENTED_OPTIONAL: &str = "
function f(x: number | undefined): number { x--; return 1; }
export function got(): number { return 1; }
";

const DECREMENTED_OPTIONAL: &str = "
function f(x: number | undefined): number { --x; return 1; }
export function got(): number { return 1; }
";

const COMPOUND_ADDED_OPTIONAL: &str = "
function f(x: number | undefined): number { x += 1; return 1; }
export function got(): number { return 1; }
";

#[test]
fn negating_an_optional_is_refused_instead_of_emitting_invalid_rust() {
    const LABEL: &str = "negated_optional";
    assert_eq!(
        node_prints(LABEL, NEGATED_OPTIONAL, "console.log(String(-undefined));"),
        "NaN",
        "{LABEL}: node negates `undefined` to NaN"
    );
    let message = refusal(LABEL, NEGATED_OPTIONAL);
    assert!(
        message.contains("`-` cannot combine an optional value"),
        "{LABEL}: the refusal must name the operator and the optional operand; got: {message}"
    );
}

#[test]
fn updating_an_optional_is_refused_instead_of_emitting_invalid_rust() {
    const NODE_TAIL: &str = "let y: number | undefined = undefined; y++; console.log(String(y));";
    for (label, source) in [
        ("incremented_optional", INCREMENTED_OPTIONAL),
        ("prefix_incremented_optional", PREFIX_INCREMENTED_OPTIONAL),
        ("postfix_decremented_optional", POSTFIX_DECREMENTED_OPTIONAL),
        ("decremented_optional", DECREMENTED_OPTIONAL),
        ("compound_added_optional", COMPOUND_ADDED_OPTIONAL),
    ] {
        assert_eq!(
            node_prints(label, source, NODE_TAIL),
            "NaN",
            "{label}: node coerces `undefined` to NaN through the update"
        );
        let message = refusal(label, source);
        assert!(
            message.contains("cannot combine an optional value"),
            "{label}: the refusal must explain the optional operand; got: {message}"
        );
    }
}

const NARROWED_NEGATION: &str = "
export function got(x: number | undefined): number {
  if (x === undefined) { return 0; }
  return -x;
}
";

const NARROWED_INCREMENT: &str = "
export function got(x: number | undefined): number {
  if (x === undefined) { return 0; }
  x++;
  return x;
}
";

#[test]
fn narrowed_optional_negation_still_compiles_and_matches_node() {
    const LABEL: &str = "narrowed_negation";
    assert_eq!(
        node_prints(
            LABEL,
            NARROWED_NEGATION,
            "console.log(String(got(undefined)) + \",\" + String(got(2)));"
        ),
        "0,-2",
        "{LABEL}: node returns 0 for `undefined` and -2 for 2"
    );
    let rust = rust_of(LABEL, NARROWED_NEGATION);
    check_generated_crate("crb_narrowed_negation", &rust);
    let main = "use ts_aot_runtime::{Bump, Ctx, Host};\n\n\
                struct NoHost;\nimpl Host for NoHost {}\n\n\
                fn main() {\n    let host = NoHost;\n    let bump = Bump::new();\n    \
                let ctx = Ctx { arena: &bump, host: &host };\n    \
                assert_eq!(crb_narrowed_negation::got(&ctx, None), 0.0);\n    \
                assert_eq!(crb_narrowed_negation::got(&ctx, Some(2.0)), -2.0);\n    \
                println!(\"ok\");\n}\n";
    let stdout = run_generated_crate("crb_narrowed_negation", &rust, main);
    assert!(stdout.contains("ok"), "{LABEL}: got stdout:\n{stdout}");
}

#[test]
fn narrowed_optional_update_still_compiles_and_matches_node() {
    const LABEL: &str = "narrowed_increment";
    assert_eq!(
        node_prints(
            LABEL,
            NARROWED_INCREMENT,
            "console.log(String(got(undefined)) + \",\" + String(got(2)));"
        ),
        "0,3",
        "{LABEL}: node returns 0 for `undefined` and 3 for 2"
    );
    let rust = rust_of(LABEL, NARROWED_INCREMENT);
    check_generated_crate("crb_narrowed_increment", &rust);
    let main = "use ts_aot_runtime::{Bump, Ctx, Host};\n\n\
                struct NoHost;\nimpl Host for NoHost {}\n\n\
                fn main() {\n    let host = NoHost;\n    let bump = Bump::new();\n    \
                let ctx = Ctx { arena: &bump, host: &host };\n    \
                assert_eq!(crb_narrowed_increment::got(&ctx, None), 0.0);\n    \
                assert_eq!(crb_narrowed_increment::got(&ctx, Some(2.0)), 3.0);\n    \
                println!(\"ok\");\n}\n";
    let stdout = run_generated_crate("crb_narrowed_increment", &rust, main);
    assert!(stdout.contains("ok"), "{LABEL}: got stdout:\n{stdout}");
}

const AWAITED_OPTIONAL: &str = "
async function f(c: boolean): Promise<number | undefined> { if (c) { return 1; } }
export async function got(c: boolean): Promise<number> {
  const v: number | undefined = await f(c);
  return v ?? 0;
}
";

const AWAITED_OPTIONAL_UNANNOTATED: &str = "
async function f(c: boolean): Promise<number | undefined> { if (c) { return 1; } }
export async function got(c: boolean): Promise<number> {
  const v = await f(c);
  v;
  return 1;
}
";

const AWAITED_VALUE: &str = "
async function f(): Promise<number> { return 5; }
export async function got(): Promise<number> {
  const v: number | undefined = await f();
  return v ?? 0;
}
";

#[test]
fn awaiting_a_promise_optional_does_not_double_wrap_the_option() {
    const LABEL: &str = "awaited_optional";
    assert_eq!(
        node_prints(
            LABEL,
            AWAITED_OPTIONAL,
            "got(true).then((v) => got(false).then((w) => console.log(String(v) + \",\" + String(w))));"
        ),
        "1,0",
        "{LABEL}: the resolved value is 1, the resolved `undefined` becomes 0"
    );
    let rust = rust_of(LABEL, AWAITED_OPTIONAL);
    let norm = compact(&rust);
    assert!(
        norm.contains("letv:Option<f64>=ts_aot_runtime::__ts_aot_await_value::<Option<f64>>"),
        "{LABEL}: `await f()` already evaluates to `Option<f64>`, so the local must be bound to \
         the awaited value directly; got:\n{rust}"
    );
    assert!(
        !norm.contains("Option::Some(ts_aot_runtime::__ts_aot_await_value"),
        "{LABEL}: the awaited value must not be wrapped in a second `Some`; got:\n{rust}"
    );
    check_generated_crate("crb_awaited_optional", &rust);
    let main = "use ts_aot_runtime::{Bump, Ctx, Host};\n\n\
                struct NoHost;\nimpl Host for NoHost {}\n\n\
                fn main() {\n    let host = NoHost;\n    let bump = Bump::new();\n    \
                let ctx = Ctx { arena: &bump, host: &host };\n    \
                let one = ts_aot_runtime::__ts_aot_run_or_poll(crb_awaited_optional::got(&ctx, true));\n    \
                assert_eq!(ts_aot_runtime::__ts_aot_await_value::<f64>(&one), 1.0);\n    \
                let zero = ts_aot_runtime::__ts_aot_run_or_poll(crb_awaited_optional::got(&ctx, false));\n    \
                assert_eq!(ts_aot_runtime::__ts_aot_await_value::<f64>(&zero), 0.0);\n    \
                println!(\"ok\");\n}\n";
    let stdout = run_generated_crate("crb_awaited_optional", &rust, main);
    assert!(stdout.contains("ok"), "{LABEL}: got stdout:\n{stdout}");
}

#[test]
fn an_unannotated_await_of_a_promise_optional_keeps_the_option() {
    const LABEL: &str = "awaited_optional_unannotated";
    let rust = rust_of(LABEL, AWAITED_OPTIONAL_UNANNOTATED);
    let norm = compact(&rust);
    assert!(
        norm.contains("letv:Option<f64>=ts_aot_runtime::__ts_aot_await_value::<Option<f64>>"),
        "{LABEL}: a recovered `Option<f64>` local must match the awaited value; got:\n{rust}"
    );
    assert!(
        !norm.contains("Option::Some(ts_aot_runtime::__ts_aot_await_value"),
        "{LABEL}: the awaited value must not be wrapped in a second `Some`; got:\n{rust}"
    );
    check_generated_crate("crb_awaited_unannotated", &rust);
}

#[test]
fn awaiting_a_promise_value_into_an_optional_target_still_wraps_some() {
    const LABEL: &str = "awaited_value";
    assert_eq!(
        node_prints(
            LABEL,
            AWAITED_VALUE,
            "got().then((v) => console.log(String(v)));"
        ),
        "5",
        "{LABEL}: the awaited number is 5"
    );
    let rust = rust_of(LABEL, AWAITED_VALUE);
    let norm = compact(&rust);
    assert!(
        norm.contains(
            "letv:Option<f64>=::core::option::Option::Some(ts_aot_runtime::__ts_aot_await_value::<f64>"
        ),
        "{LABEL}: a `Promise<number>` awaited into a `number | undefined` target is still lifted \
         into `Some`; got:\n{rust}"
    );
    let stdout = run_generated_crate(
        "crb_awaited_value",
        &rust,
        &awaited_main("crb_awaited_value", "got(&ctx)", "5.0"),
    );
    assert!(stdout.contains("ok"), "{LABEL}: got stdout:\n{stdout}");
}
