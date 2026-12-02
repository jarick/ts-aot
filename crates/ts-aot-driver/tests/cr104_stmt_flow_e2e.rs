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

fn node_stdout(label: &str, source: &str, tail: &str) -> std::process::Output {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_cr104_{}_{}_{}",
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
    output
}

fn node_prints(label: &str, source: &str, tail: &str) -> String {
    let output = node_stdout(label, source, tail);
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

fn generated_main(package: &str, expected: f64) -> String {
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\n\
         struct NoHost;\nimpl Host for NoHost {{}}\n\n\
         fn main() {{\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    \
         assert_eq!({package}::got(&ctx), {expected:?}_f64);\n    println!(\"ok\");\n}}\n"
    )
}

fn assert_crate_number(label: &str, package: &str, source: &str, expected: f64) {
    let rust = rust_of(label, source);
    let stdout = run_generated_crate(package, &rust, &generated_main(package, expected));
    assert!(stdout.contains("ok"), "{label}: got stdout:\n{stdout}");
}

fn refusal_message(label: &str, source: &str, code: &str) -> String {
    let out = compile(source);
    out.diagnostics
        .errors()
        .find(|diagnostic| diagnostic.code.as_str() == code)
        .unwrap_or_else(|| {
            panic!(
                "{label}: expected a {code} error; got {:?}",
                out.diagnostics
            )
        })
        .message
        .clone()
}

const PROVEN_IF_BRANCHES: &str = "
function alwaysNull(): number | null {
  if (true) { return null; }
}
function negatedFalse(): number | null {
  if (!false) { return null; }
}
function unreachableThen(): number | null {
  if (false) { return 1; }
  return null;
}
export function got(): number {
  return (alwaysNull() === null ? 1 : 0) + (negatedFalse() === null ? 2 : 0) \
    + (unreachableThen() === null ? 4 : 0);
}
";

const UNKNOWN_IF_BRANCH: &str = "
function maybe(c: boolean): number | null {
  if (c) { return null; }
}
export function got(): number { return 1; }
";

#[test]
fn an_if_with_a_proven_condition_keeps_only_the_reachable_branch() {
    const LABEL: &str = "proven_if";
    assert_eq!(
        node_prints(LABEL, PROVEN_IF_BRANCHES, "console.log(String(got()));"),
        "7",
        "{LABEL}: node must return null from every proven branch"
    );
    assert_crate_number(LABEL, "cr104_proven_if", PROVEN_IF_BRANCHES, 7.0);
}

#[test]
fn an_if_with_an_unknown_condition_still_keeps_both_paths() {
    const LABEL: &str = "unknown_if";
    let message = refusal_message(LABEL, UNKNOWN_IF_BRANCH, "P0025");
    assert!(
        message.contains("cannot be told apart from `null`"),
        "{LABEL}: an unknown condition can complete the function with `undefined`; got: {message}"
    );
    let out = compile(UNKNOWN_IF_BRANCH);
    assert!(
        out.rust_source.is_none(),
        "{LABEL}: a refused source must not emit rust"
    );
}

const SYNC_PROMISE_FALLTHROUGH: &str = "
function f(): Promise<number | undefined> { }
export function got(): number { return 1; }
";

const ASYNC_PROMISE_FALLTHROUGH: &str = "
async function f(): Promise<number | undefined> { }
export function got(): number { return 1; }
";

#[test]
fn a_synchronous_promise_return_does_not_synthesize_a_fulfilled_promise() {
    const LABEL: &str = "sync_promise";
    assert_eq!(
        node_prints(LABEL, SYNC_PROMISE_FALLTHROUGH, "console.log(typeof f());"),
        "undefined",
        "{LABEL}: a non-async function that falls through returns `undefined`, not a promise"
    );
    let rust = rust_of(LABEL, SYNC_PROMISE_FALLTHROUGH);
    let norm = compact(&rust);
    assert!(
        norm.contains("unreachable!"),
        "{LABEL}: the unsupported synchronous promise fallthrough must stay unreachable; got:\n{rust}"
    );
    assert!(
        !norm.contains("__ts_aot_promise_resolve_value"),
        "{LABEL}: a synchronous function must not resolve a fulfilled promise; got:\n{rust}"
    );
    assert_crate_number(LABEL, "cr104_sync_promise", SYNC_PROMISE_FALLTHROUGH, 1.0);
}

#[test]
fn an_async_promise_return_still_resolves_the_absent_value() {
    const LABEL: &str = "async_promise";
    assert_eq!(
        node_prints(LABEL, ASYNC_PROMISE_FALLTHROUGH, "console.log(typeof f());"),
        "object",
        "{LABEL}: an async function returns a promise"
    );
    let rust = rust_of(LABEL, ASYNC_PROMISE_FALLTHROUGH);
    let norm = compact(&rust);
    assert!(
        norm.contains(
            "__ts_aot_promise_resolve_value::<Option<f64>>(::core::option::Option::None)"
        ),
        "{LABEL}: an async promise payload that includes `undefined` must resolve `None`; got:\n{rust}"
    );
    assert_crate_number(LABEL, "cr104_async_promise", ASYNC_PROMISE_FALLTHROUGH, 1.0);
}

const DIVERGING_TRY_WITH_FINALLY_BREAK: &str = "
function f(c: boolean): number | null {
  if (c) { return null; }
  while (true) { try { while (true) { } } finally { break; } }
}
export function got(): number { return f(true) === null ? 1 : 2; }
";

const EMPTY_TRY_WITH_FINALLY_BREAK: &str = "
function f(c: boolean): number | null {
  if (c) { return null; }
  while (true) { try { } finally { break; } }
}
export function got(): number { return 1; }
";

#[test]
fn a_diverging_try_body_never_enters_its_finally() {
    const LABEL: &str = "diverging_try_finally";
    assert_eq!(
        node_prints(
            LABEL,
            DIVERGING_TRY_WITH_FINALLY_BREAK,
            "console.log(String(got()));"
        ),
        "1",
        "{LABEL}: f(true) returns null"
    );
    assert_crate_number(
        LABEL,
        "cr104_diverging_try",
        DIVERGING_TRY_WITH_FINALLY_BREAK,
        1.0,
    );
}

#[test]
fn an_empty_try_body_still_enters_its_finally() {
    const LABEL: &str = "empty_try_finally";
    let message = refusal_message(LABEL, EMPTY_TRY_WITH_FINALLY_BREAK, "P0025");
    assert!(
        message.contains("cannot be told apart from `null`"),
        "{LABEL}: the finally's break can leave the loop, so the function completes with \
         `undefined`; got: {message}"
    );
}

const CAPTURED_LOCAL_FLIPPED_BY_A_CALL: &str = "
function f(): number | undefined {
  const flip = (): void => { d = true; };
  let d = false;
  while (true) {
    flip();
    if (d) { break; }
    return 1;
  }
}
export function got(): number { return f() ?? 7; }
";

#[test]
fn a_call_that_can_flip_a_captured_local_invalidates_its_fact() {
    const LABEL: &str = "captured_local_flip";
    assert_eq!(
        node_prints(
            LABEL,
            CAPTURED_LOCAL_FLIPPED_BY_A_CALL,
            "console.log(String(got()));"
        ),
        "7",
        "{LABEL}: `flip()` sets `d`, the loop leaves and `f` returns `undefined`"
    );
    let rust = rust_of(LABEL, CAPTURED_LOCAL_FLIPPED_BY_A_CALL);
    assert!(
        compact(&rust).contains("return::core::option::Option::None;"),
        "{LABEL}: the loop can leave, so the function tail must return the absent value; got:\n{rust}"
    );
    assert_crate_number(
        LABEL,
        "cr104_captured_flip",
        CAPTURED_LOCAL_FLIPPED_BY_A_CALL,
        7.0,
    );
}

const SWITCH_FALLTHROUGH_RETURNS: &str = "
function f(x: number): number | null {
  switch (x) { case 1: case 2: return null; default: return null; }
}
export function got(): number { return (f(1) === null ? 1 : 0) + (f(3) === null ? 2 : 0); }
";

#[test]
fn a_switch_case_that_falls_through_still_reaches_the_next_case() {
    const LABEL: &str = "switch_fallthrough";
    assert_eq!(
        node_prints(
            LABEL,
            SWITCH_FALLTHROUGH_RETURNS,
            "console.log(String(got()));"
        ),
        "3",
        "{LABEL}: both a matching and a non-matching discriminant return null"
    );
    assert_crate_number(
        LABEL,
        "cr104_switch_fallthrough",
        SWITCH_FALLTHROUGH_RETURNS,
        3.0,
    );
}

const ASYNC_NULL_ONLY_BARE_RETURN: &str = "
async function f(): Promise<number | null> { return; }
export function got(): number { return 1; }
";

const ASYNC_NULL_ONLY_EMPTY_BODY: &str = "
async function f(): Promise<number | null> { }
export function got(): number { return 1; }
";

const ASYNC_UNDEFINED_BARE_RETURN: &str = "
async function f(): Promise<number | undefined> { return; }
export function got(): number { return 1; }
";

#[test]
fn a_bare_return_in_a_null_only_async_function_is_refused_like_an_empty_body() {
    const LABEL: &str = "async_null_only_bare_return";
    assert_eq!(
        node_prints(
            LABEL,
            ASYNC_NULL_ONLY_BARE_RETURN,
            "f().then((v) => console.log(v === undefined ? \"undefined\" : String(v)));",
        ),
        "undefined",
        "{LABEL}: node resolves the promise with `undefined`"
    );
    let bare = refusal_message(LABEL, ASYNC_NULL_ONLY_BARE_RETURN, "P0025");
    let empty = refusal_message(LABEL, ASYNC_NULL_ONLY_EMPTY_BODY, "P0025");
    assert!(
        bare.contains("an async function whose promise payload allows only `null`"),
        "{LABEL}: the refusal must explain the async payload limit; got: {bare}"
    );
    assert_eq!(
        bare, empty,
        "{LABEL}: a bare `return;` and an empty body must produce the same refusal"
    );
}

#[test]
fn a_bare_return_in_an_undefined_async_payload_still_resolves_none() {
    const LABEL: &str = "async_undefined_bare_return";
    let rust = rust_of(LABEL, ASYNC_UNDEFINED_BARE_RETURN);
    assert!(
        compact(&rust).contains(
            "__ts_aot_promise_resolve_value::<Option<f64>>(::core::option::Option::None)"
        ),
        "{LABEL}: a payload that includes `undefined` keeps resolving `None`; got:\n{rust}"
    );
    assert_crate_number(
        LABEL,
        "cr104_async_undefined",
        ASYNC_UNDEFINED_BARE_RETURN,
        1.0,
    );
}

const DEAD_THROW_AFTER_RETURN: &str = "
function f(): number | null {
  try { return null; throw 1; } catch { }
}
export function got(): number { return f() === null ? 1 : 2; }
";

const CALL_IN_THE_RETURN_EXPRESSION: &str = "
function h(): number { return 1; }
function f(): number | null { try { return h(); } catch { } }
export function got(): number { return 1; }
";

#[test]
fn a_dead_throw_does_not_make_the_catch_reachable() {
    const LABEL: &str = "dead_throw";
    assert_eq!(
        node_prints(
            LABEL,
            DEAD_THROW_AFTER_RETURN,
            "console.log(String(got()));"
        ),
        "1",
        "{LABEL}: the try returns before the throw, so the catch cannot run"
    );
    let rust = rust_of(LABEL, DEAD_THROW_AFTER_RETURN);
    assert!(
        compact(&rust).contains("unreachable!"),
        "{LABEL}: the empty catch must not add a completion path; got:\n{rust}"
    );
    assert_crate_number(LABEL, "cr104_dead_throw", DEAD_THROW_AFTER_RETURN, 1.0);
}

#[test]
fn a_call_in_the_terminating_statement_keeps_the_catch_reachable() {
    const LABEL: &str = "call_in_return";
    let message = refusal_message(LABEL, CALL_IN_THE_RETURN_EXPRESSION, "P0025");
    assert!(
        message.contains("cannot be told apart from `null`"),
        "{LABEL}: the call in the return expression can throw into the empty catch; got: {message}"
    );
}

const DIVERGING_WHILE_IN_TRY: &str = "
function f(x: number): number | null {
  switch (x) { case 1: try { while (true) { } } catch { break; } default: return 4; }
}
export function got(): number { return f(2) === null ? 1 : 2; }
";

const THROWING_WHILE_IN_TRY: &str = "
function f(x: number): number | null {
  switch (x) { case 1: try { while (true) { throw 1; } } catch { break; } default: return 4; }
}
export function got(): number { return 1; }
";

#[test]
fn a_provably_true_while_that_cannot_break_does_not_reach_its_catch() {
    const LABEL: &str = "diverging_while_in_try";
    assert_eq!(
        node_prints(LABEL, DIVERGING_WHILE_IN_TRY, "console.log(String(got()));"),
        "2",
        "{LABEL}: f(2) takes the default arm"
    );
    assert_crate_number(LABEL, "cr104_diverging_while", DIVERGING_WHILE_IN_TRY, 2.0);
}

#[test]
fn a_throwing_while_inside_a_try_still_reaches_its_catch() {
    const LABEL: &str = "throwing_while_in_try";
    assert_eq!(
        node_prints(LABEL, THROWING_WHILE_IN_TRY, "console.log(String(f(1)));"),
        "undefined",
        "{LABEL}: the caught throw breaks out of the switch, so `f(1)` returns `undefined`"
    );
    let message = refusal_message(LABEL, THROWING_WHILE_IN_TRY, "P0025");
    assert!(
        message.contains("cannot be told apart from `null`"),
        "{LABEL}: the catch's break can leave the switch, so `undefined` is indistinguishable \
         from `null`; got: {message}"
    );
}
