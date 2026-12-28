use std::sync::atomic::{AtomicU64, Ordering};

use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};
use ts_aot_test_support::{check_generated_crate, run_generated_crate, run_generated_crate_output};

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
        "ts_aot_rd95_node_{}_{}_{}",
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

fn tla_call(package: &str, rust: &str) -> String {
    if rust.contains("__ts_aot_dispatch_ts_aot_tla_main") {
        format!("    {package}::__ts_aot_dispatch_ts_aot_tla_main(&ctx, &[]);\n")
    } else {
        String::new()
    }
}

fn main_that_prints_string(package: &str, rust: &str) -> String {
    let tla = tla_call(package, rust);
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\n\
         struct NoHost;\n\
         impl Host for NoHost {{}}\n\n\
         fn main() {{\n    \
         let host = NoHost;\n    \
         let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n\
         {tla}    \
         println!(\"{{}}\", {package}::got(&ctx).to_std_string_lossy());\n}}\n"
    )
}

fn main_that_prints_bigint(package: &str, rust: &str) -> String {
    let tla = tla_call(package, rust);
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\n\
         struct NoHost;\n\
         impl Host for NoHost {{}}\n\n\
         fn main() {{\n    \
         let host = NoHost;\n    \
         let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n\
         {tla}    \
         let value = {package}::got(&ctx);\n    \
         println!(\"{{}}\", ts_aot_runtime::__ts_aot_bigint_to_string(&value, None));\n}}\n"
    )
}

fn main_that_prints_awaited_string(package: &str, rust: &str) -> String {
    let tla = tla_call(package, rust);
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\n\
         struct NoHost;\n\
         impl Host for NoHost {{}}\n\n\
         fn main() {{\n    \
         let host = NoHost;\n    \
         let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n\
         {tla}    \
         let promise = ts_aot_runtime::__ts_aot_run_or_poll({package}::got(&ctx));\n    \
         println!(\"{{}}\", ts_aot_runtime::__ts_aot_await_value::<ts_aot_runtime::JsString>(&promise).to_std_string_lossy());\n}}\n"
    )
}

fn assert_runs_like_node(
    label: &str,
    package: &str,
    source: &str,
    trailer: &str,
    main: fn(&str, &str) -> String,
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
    let stdout = run_generated_crate(package, &rust, &main(package, &rust));
    let printed: Vec<String> = stdout.lines().map(|line| line.trim().to_owned()).collect();
    assert_eq!(
        printed, expected,
        "{label}: the generated crate must print what node prints; rust:\n{rust}"
    );
    rust
}

fn assert_throws_like_node(
    label: &str,
    package: &str,
    source: &str,
    trailer: &str,
    needle: &str,
    main: fn(&str, &str) -> String,
) {
    let node = node_output(label, source, trailer);
    assert!(
        !node.status.success(),
        "{label}: node --experimental-strip-types must reject the fixture"
    );
    let node_stderr = String::from_utf8_lossy(&node.stderr);
    assert!(
        node_stderr.contains(needle),
        "{label}: node must report {needle:?}; stderr:\n{node_stderr}"
    );
    let out = compile(source);
    assert!(
        !out.has_errors(),
        "{label}: the AOT compiler must accept the fixture and raise the error at runtime; got {:?}",
        out.diagnostics
    );
    let rust = out.rust_source.expect("the fixture must emit Rust");
    let main = main(package, &rust);
    let generated = run_generated_crate_output(package, &rust, &main);
    let stderr = String::from_utf8_lossy(&generated.stderr);
    assert!(
        !generated.status.success(),
        "{label}: the generated crate must abort; stdout:\n{}stderr:\n{stderr}",
        String::from_utf8_lossy(&generated.stdout)
    );
    assert!(
        stderr.contains(needle),
        "{label}: the generated crate must report {needle:?}; stderr:\n{stderr}"
    );
}

const WEAK_IDENTITY_SOURCE: &str = r#"
class K { n: number = 0; }
function checkClass(ws: WeakSet<K>, k: K, alias: K): boolean {
  ws.add(k);
  return ws.has(alias);
}
function checkArray(ws: WeakSet<number[]>, k: number[], alias: number[]): boolean {
  ws.add(k);
  return ws.has(alias);
}
export function classAlias(): number {
  const ws: WeakSet<K> = new WeakSet();
  const a = new K();
  const b = a;
  ws.add(a);
  return ws.has(b) ? 1 : 0;
}
export function classAliasMap(): number {
  const wm: WeakMap<K, i64> = new WeakMap();
  const a = new K();
  const b = a;
  wm.set(a, 7);
  return wm.get(b);
}
export function arrayAlias(): number {
  const ws: WeakSet<number[]> = new WeakSet();
  const a: number[] = [1, 2];
  const b = a;
  ws.add(a);
  return ws.has(b) ? 1 : 0;
}
export function arrayAliasMap(): number {
  const wm: WeakMap<number[], i64> = new WeakMap();
  const a: number[] = [1, 2];
  const b = a;
  wm.set(a, 7);
  return wm.get(b);
}
export function paramClass(): number {
  const ws: WeakSet<K> = new WeakSet();
  const a = new K();
  return checkClass(ws, a, a) ? 1 : 0;
}
export function paramArray(): number {
  const ws: WeakSet<number[]> = new WeakSet();
  const a: number[] = [1, 2];
  return checkArray(ws, a, a) ? 1 : 0;
}
export function distinct(): number {
  const ws: WeakSet<K> = new WeakSet();
  const a = new K();
  a.n = 1;
  const b = new K();
  b.n = 1;
  ws.add(a);
  return ws.has(b) ? 1 : 0;
}
export function distinctArray(): number {
  const ws: WeakSet<number[]> = new WeakSet();
  const a: number[] = [1];
  const b: number[] = [1];
  ws.add(a);
  return ws.has(b) ? 1 : 0;
}
export function deletion(): number {
  const wm: WeakMap<K, i64> = new WeakMap();
  const a = new K();
  const b = a;
  wm.set(a, 7);
  wm.delete(b);
  return wm.has(a) ? 1 : 0;
}
export function got(): string {
  let out = "";
  out = out + classAlias() + ",";
  out = out + classAliasMap() + ",";
  out = out + arrayAlias() + ",";
  out = out + arrayAliasMap() + ",";
  out = out + paramClass() + ",";
  out = out + paramArray() + ",";
  out = out + distinct() + ",";
  out = out + distinctArray() + ",";
  out = out + deletion();
  return out;
}
"#;

#[test]
fn weak_identity_matches_node_for_aliases_parameters_distinct_objects_and_deletion() {
    assert_runs_like_node(
        "rd95_weak_identity",
        "rd95weakidentity",
        WEAK_IDENTITY_SOURCE,
        "console.log(got());",
        main_that_prints_string,
    );
}

const JSON_UNDEFINED_SOURCE: &str = r#"
type NullableString = string | null;
export function got(): string {
  const v: string | undefined = undefined;
  const n: NullableString | undefined = undefined;
  const u: string | null = null;
  const arr: (string | undefined)[] = ["x", undefined, "y"];
  let out = "";
  out = out + typeof JSON.stringify(v) + "|";
  out = out + typeof JSON.stringify(n) + "|";
  out = out + JSON.stringify(u) + "|";
  out = out + JSON.stringify(arr) + "|";
  out = out + JSON.stringify(v);
  return out;
}
"#;

#[test]
fn json_stringify_top_level_undefined_matches_node() {
    assert_runs_like_node(
        "rd95_json_undefined",
        "rd95jsonundefined",
        JSON_UNDEFINED_SOURCE,
        "console.log(got());",
        main_that_prints_string,
    );
}

const LOCALE_VALID_SOURCE: &str = r#"
export function got(): string {
  let out = "";
  out = out + "i".toLocaleUpperCase("en-US-u-ca-gregory") + "|";
  out = out + "i".toLocaleUpperCase("en-t-en") + "|";
  out = out + "i".toLocaleUpperCase("tr") + "|";
  out = out + "i".toLocaleUpperCase("en-US") + "|";
  out = out + "i".toLocaleUpperCase("invalid");
  return out;
}
"#;

#[test]
fn valid_locale_tags_keep_matching_node() {
    assert_runs_like_node(
        "rd95_locale_valid",
        "rd95localevalid",
        LOCALE_VALID_SOURCE,
        "console.log(got());",
        main_that_prints_string,
    );
}

#[test]
fn out_of_order_locale_tags_abort_like_node() {
    for (index, tag) in ["en-US-Latn", "en-1901-Latn", "en-1901-US"]
        .into_iter()
        .enumerate()
    {
        let label = format!("rd95_locale_order_{index}");
        let package = format!("rd95localeorder{index}");
        let source = format!(
            "export function got(): string {{ return \"i\".toLocaleUpperCase(\"{tag}\"); }}"
        );
        let needle = format!("RangeError: Invalid language tag: {tag}");
        assert_throws_like_node(
            &label,
            &package,
            &source,
            "console.log(got());",
            &needle,
            main_that_prints_string,
        );
    }
}

const ASYNC_SURROGATE_SOURCE: &str = r#"
export async function got(): Promise<string> {
  const lone = JSON.parse<string>("\"\\uD800\"");
  try {
    await Promise.reject("a" + lone + "b");
  } catch (e) {
    return (e as string).charCodeAt(1).toString();
  }
  return "none";
}
"#;

#[test]
fn promise_rejection_preserves_a_lone_surrogate_through_await_catch() {
    assert_runs_like_node(
        "rd95_async_surrogate",
        "rd95asyncsurrogate",
        ASYNC_SURROGATE_SOURCE,
        "got().then((v) => console.log(v));",
        main_that_prints_awaited_string,
    );
}

const BIGINT_STRING_BITS_SOURCE: &str = r#"
function asInt(bits: string): string {
  return BigInt.asIntN(bits, 1n).toString();
}
export function got(): string {
  const bits: string = "8";
  let out = "";
  out = out + BigInt.asIntN(bits, 1n).toString() + "|";
  out = out + BigInt.asUintN(bits, -1n).toString() + "|";
  out = out + BigInt.asIntN("0x8", 1n).toString() + "|";
  out = out + asInt("8");
  return out;
}
"#;

#[test]
fn bigint_as_int_n_accepts_string_typed_bits_like_node() {
    let rust = assert_runs_like_node(
        "rd95_bigint_string_bits",
        "rd95bigintstringbits",
        BIGINT_STRING_BITS_SOURCE,
        "console.log(got());",
        main_that_prints_string,
    );
    assert!(
        rust.contains("__ts_aot_string_to_number"),
        "a non-literal string bits argument must convert through the runtime string-to-number \
         helper; got:\n{rust}"
    );
}

const BIGINT_LIMIT_MUL_SOURCE: &str = r"
export function got(): bigint {
  const x = 1n << (1n << 30n) - 1n;
  const y = x;
  return x * y;
}
";

#[test]
fn bigint_multiplication_above_the_size_limit_aborts_like_node() {
    assert_throws_like_node(
        "rd95_bigint_limit_mul",
        "rd95bigintlimitmul",
        BIGINT_LIMIT_MUL_SOURCE,
        "console.log(String(got()));",
        "RangeError: Maximum BigInt size exceeded",
        main_that_prints_bigint,
    );
}
