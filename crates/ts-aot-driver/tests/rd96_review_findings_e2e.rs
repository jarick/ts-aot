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

fn node_output(label: &str, source: &str, trailer: &str) -> std::process::Output {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_rd96_node_{}_{}_{}",
        std::process::id(),
        label,
        counter
    ));
    std::fs::create_dir_all(&dir).expect("create the node fixture directory");
    let file = dir.join("fixture.ts");
    std::fs::write(&file, format!("{source}\n{trailer}\n")).expect("write the node fixture");
    let output = std::process::Command::new("node")
        .arg("--experimental-strip-types")
        .arg(&file)
        .output()
        .expect("run node --experimental-strip-types");
    let _ = std::fs::remove_dir_all(&dir);
    output
}

fn node_lines(label: &str, source: &str, trailer: &str) -> Vec<String> {
    let output = node_output(label, source, trailer);
    assert!(
        output.status.success(),
        "{label}: node --experimental-strip-types must run the fixture;\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|line| line.trim().to_owned())
        .collect()
}

fn main_that_prints_string(package: &str) -> String {
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\n\
         struct NoHost;\n\
         impl Host for NoHost {{}}\n\n\
         fn main() {{\n    \
         let host = NoHost;\n    \
         let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    \
         println!(\"{{}}\", {package}::got(&ctx).to_std_string_lossy());\n}}\n"
    )
}

fn main_that_prints_awaited_string(package: &str) -> String {
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\n\
         struct NoHost;\n\
         impl Host for NoHost {{}}\n\n\
         fn main() {{\n    \
         let host = NoHost;\n    \
         let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    \
         let promise = ts_aot_runtime::__ts_aot_run_or_poll({package}::got(&ctx));\n    \
         println!(\"{{}}\", ts_aot_runtime::__ts_aot_await_value::<ts_aot_runtime::JsString>(&promise).to_std_string_lossy());\n}}\n"
    )
}

fn assert_runs_like_node(
    label: &str,
    package: &str,
    source: &str,
    trailer: &str,
    main: fn(&str) -> String,
) -> String {
    let expected = node_lines(label, source, trailer);
    let out = compile(source);
    assert!(
        !out.has_errors(),
        "{label}: the AOT compiler must accept this source; got {:?}",
        out.diagnostics
    );
    let rust = out.rust_source.expect("an accepted source must emit Rust");
    check_generated_crate(package, &rust);
    let stdout = run_generated_crate(package, &rust, &main(package));
    let printed: Vec<String> = stdout.lines().map(|line| line.trim().to_owned()).collect();
    assert_eq!(
        printed, expected,
        "{label}: the generated crate must print what node prints; rust:\n{rust}"
    );
    rust
}

fn assert_refused(label: &str, source: &str, code: &str, needle: &str) {
    let out = compile(source);
    let errors: Vec<(&str, &str)> = out
        .diagnostics
        .errors()
        .map(|diagnostic| (diagnostic.code.as_str(), diagnostic.message.as_str()))
        .collect();
    assert!(
        errors
            .iter()
            .any(|(error_code, message)| *error_code == code && message.contains(needle)),
        "{label}: the compiler must refuse this source with {code} ({needle}); got {errors:?}"
    );
    assert!(
        out.rust_source.is_none(),
        "{label}: a refused source must not emit Rust"
    );
}

const WEAK_KEY_RETENTION_SOURCE: &str = r#"
class K { n: number = 0; }
function makeMap(): WeakMap<K, i64> {
  const k = new K();
  const m: WeakMap<K, i64> = new WeakMap();
  m.set(k, 7);
  return m;
}
function makeSet(): WeakSet<K> {
  const k = new K();
  const s: WeakSet<K> = new WeakSet();
  s.add(k);
  return s;
}
export function got(): string {
  const wm = makeMap();
  const ws = makeSet();
  let out = "";
  for (let i = 0; i < 1000; i = i + 1) {
    const fresh = new K();
    if (wm.has(fresh)) { out = out + "m" + i.toString() + ":"; }
    if (ws.has(fresh)) { out = out + "s" + i.toString() + ":"; }
  }
  return out;
}
"#;

#[test]
fn weak_containers_retain_their_key_objects() {
    assert_runs_like_node(
        "rd96_weak_key_retention",
        "rd96weakkeys",
        WEAK_KEY_RETENTION_SOURCE,
        "console.log(got());",
        main_that_prints_string,
    );
}

const HANDLE_KEY_RETENTION_SOURCE: &str = r#"
class K { n: number = 0; }
function makePromiseMap(): WeakMap<Promise<number>, i64> {
  const k: Promise<number> = Promise.resolve(1);
  const m: WeakMap<Promise<number>, i64> = new WeakMap();
  m.set(k, 7);
  return m;
}
function makeBufferMap(): WeakMap<ArrayBuffer, i64> {
  const k: ArrayBuffer = new ArrayBuffer(4);
  const m: WeakMap<ArrayBuffer, i64> = new WeakMap();
  m.set(k, 7);
  return m;
}
function makeRefMap(): WeakMap<WeakRef<K>, i64> {
  const target = new K();
  const k: WeakRef<K> = new WeakRef<K>(target);
  const m: WeakMap<WeakRef<K>, i64> = new WeakMap();
  m.set(k, 7);
  return m;
}
export function got(): string {
  const mp = makePromiseMap();
  const mb = makeBufferMap();
  const mr = makeRefMap();
  let out = "";
  for (let i = 0; i < 1000; i = i + 1) {
    const p: Promise<number> = Promise.resolve(1);
    const b: ArrayBuffer = new ArrayBuffer(4);
    const target = new K();
    const r: WeakRef<K> = new WeakRef<K>(target);
    if (mp.has(p)) { out = out + "p" + i.toString() + ":"; }
    if (mb.has(b)) { out = out + "b" + i.toString() + ":"; }
    if (mr.has(r)) { out = out + "r" + i.toString() + ":"; }
  }
  return out;
}
"#;

#[test]
fn weak_containers_retain_promise_buffer_and_weak_ref_keys() {
    assert_runs_like_node(
        "rd96_weak_handle_keys",
        "rd96weakhandles",
        HANDLE_KEY_RETENTION_SOURCE,
        "console.log(got());",
        main_that_prints_string,
    );
}

const JSON_BOTH_NULLISH_SOURCE: &str = r#"
export function got(): string {
  const n: string | null | undefined = null;
  return typeof JSON.stringify(n) + "|" + (JSON.stringify(n) + "");
}
"#;

#[test]
fn json_stringify_refuses_a_collapsed_null_and_undefined_optional() {
    assert_refused(
        "rd96_json_both_nullish",
        JSON_BOTH_NULLISH_SOURCE,
        "E0406",
        "JSON.stringify",
    );
}

const JSON_NESTED_NULLISH_SOURCE: &str = r#"
type Nullable = string | null;
function nested(x: Nullable | undefined): string {
  return typeof JSON.stringify(x) + "|" + JSON.stringify(x);
}
export function got(): string {
  const n: Nullable = null;
  const u: Nullable | undefined = undefined;
  const x: string | null = null;
  const y: string | undefined = undefined;
  return nested(n) + "|" + nested(u) + "|" + JSON.stringify(x) + "|" + typeof JSON.stringify(y) + "|" + JSON.stringify(y);
}
"#;

#[test]
fn json_stringify_keeps_nested_and_single_nullish_kinds_like_node() {
    assert_runs_like_node(
        "rd96_json_nested_nullish",
        "rd96jsonnested",
        JSON_NESTED_NULLISH_SOURCE,
        "console.log(got());",
        main_that_prints_string,
    );
}

const INLINE_COMPARISON_SOURCE: &str = r#"
export function got(): string {
  const u: string | undefined = undefined;
  const s: string = "x";
  let out = "";
  out = out + (JSON.stringify(u) === undefined);
  out = out + "|";
  out = out + (s === "x");
  out = out + "|";
  out = out + (1 + 1 === 2);
  return out;
}
"#;

#[test]
fn inline_comparisons_are_typed_as_booleans_for_consumers() {
    assert_runs_like_node(
        "rd96_inline_comparison",
        "rd96inlinecmp",
        INLINE_COMPARISON_SOURCE,
        "console.log(got());",
        main_that_prints_string,
    );
}

const PROMISE_REJECT_REASON_SOURCE: &str = r#"
async function rejNum(): Promise<string> {
  const n: number = 42;
  try { await Promise.reject(n); } catch (e) { return typeof e + ":" + (e as number).toString(); }
  return "none";
}
async function rejBool(): Promise<string> {
  const b: boolean = true;
  try { await Promise.reject(b); } catch (e) { return typeof e + ":" + ((e as boolean) ? "true" : "false"); }
  return "none";
}
async function rejStr(): Promise<string> {
  const s: string = "s";
  try { await Promise.reject(s); } catch (e) { return typeof e + ":" + (e as string); }
  return "none";
}
async function rejBig(): Promise<string> {
  const b: bigint = 7n;
  try { await Promise.reject(b); } catch (e) { return typeof e; }
  return "none";
}
export async function got(): Promise<string> {
  return (await rejNum()) + "|" + (await rejBool()) + "|" + (await rejStr()) + "|" + (await rejBig());
}
"#;

#[test]
fn promise_reject_preserves_primitive_reason_kinds_like_node() {
    assert_runs_like_node(
        "rd96_promise_reject_reasons",
        "rd96rejreason",
        PROMISE_REJECT_REASON_SOURCE,
        "got().then((v) => console.log(v));",
        main_that_prints_awaited_string,
    );
}

const AWAIT_REJECTED_SOURCE: &str = r#"
async function inner(): Promise<void> { await Promise.reject(42); }
export async function got(): Promise<string> {
  try { await inner(); } catch (e) { return typeof e + ":" + (e as number).toString(); }
  return "none";
}
"#;

#[test]
fn await_of_a_rejected_promise_keeps_the_original_reason() {
    assert_runs_like_node(
        "rd96_await_rejected",
        "rd96awaitrej",
        AWAIT_REJECTED_SOURCE,
        "got().then((v) => console.log(v));",
        main_that_prints_awaited_string,
    );
}

const OPTIONAL_END_SOURCE: &str = r#"
function both(): string {
  const e: number | null | undefined = null;
  return "abcdef".substring(1, e);
}
"#;

#[test]
fn string_end_argument_refuses_a_collapsed_null_and_undefined_optional() {
    assert_refused(
        "rd96_string_end_both",
        OPTIONAL_END_SOURCE,
        "E0300",
        "end argument",
    );
}

const OPTIONAL_END_NESTED_SOURCE: &str = r#"
type MaybeNumber = number | null;
function ends(e: MaybeNumber | undefined, u: MaybeNumber | undefined): string {
  return "abcdef".substring(1, e) + "|" + "abcdef".slice(1, e) + "|" + "abcdef".substring(1, u) + "|" + "abcdef".slice(1, u);
}
export function got(): string {
  const n: number | null = null;
  const d: number | undefined = undefined;
  const e: MaybeNumber = null;
  const u: MaybeNumber | undefined = undefined;
  return ends(e, u) + "|" + "abcdef".substring(1, n) + "|" + "abcdef".substring(1, d);
}
"#;

#[test]
fn string_end_argument_keeps_nested_and_single_nullish_kinds_like_node() {
    assert_runs_like_node(
        "rd96_string_end_nested",
        "rd96strendnested",
        OPTIONAL_END_NESTED_SOURCE,
        "console.log(got());",
        main_that_prints_string,
    );
}

const LOCALE_DUPLICATE_VARIANT_SOURCE: &str = r#"
function one(): string {
  try { return "i".toLocaleUpperCase("abcdef-abcde-ABCDE"); } catch (e: string) { return e; }
}
function two(): string {
  try { return "i".toLocaleUpperCase("en-abcde-ABCDE"); } catch (e: string) { return e; }
}
function ok(): string {
  return "i".toLocaleUpperCase("en-US");
}
export function got(): string {
  return one() + "|" + two() + "|" + ok();
}
"#;

#[test]
fn locale_duplicate_variants_compare_case_insensitively_and_throw_lowercased_like_node() {
    assert_runs_like_node(
        "rd96_locale_duplicate",
        "rd96localedup",
        LOCALE_DUPLICATE_VARIANT_SOURCE,
        "console.log(got());",
        main_that_prints_string,
    );
}

const RADIX_SIGN_SOURCE: &str = r#"
export function got(): string {
  const s: string = "0x+1";
  const h: string = "0x10";
  return BigInt.asIntN(s, 1n).toString() + "|" + BigInt.asIntN(h, 8n).toString();
}
"#;

#[test]
fn string_to_number_rejects_a_signed_radix_literal_like_node() {
    assert_runs_like_node(
        "rd96_radix_sign",
        "rd96radixsign",
        RADIX_SIGN_SOURCE,
        "console.log(got());",
        main_that_prints_string,
    );
}

const OPTIONAL_RECEIVER_SOURCE: &str = r#"
function maybeNull(): number | null { return null; }
function maybeUndefined(): number | undefined { return undefined; }
function nullMessage(): string {
  try { return maybeNull().toFixed(2); } catch (e: string) { return e; }
}
function undefinedMessage(): string {
  try { return maybeUndefined().toFixed(2); } catch (e: string) { return e; }
}
export function got(): string {
  return nullMessage() + "|" + undefinedMessage();
}
"#;

#[test]
fn optional_receiver_type_error_names_null_and_undefined_like_node() {
    assert_runs_like_node(
        "rd96_optional_receiver",
        "rd96optreceiver",
        OPTIONAL_RECEIVER_SOURCE,
        "console.log(got());",
        main_that_prints_string,
    );
}
