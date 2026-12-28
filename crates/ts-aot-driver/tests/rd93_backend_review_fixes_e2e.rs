use std::sync::atomic::{AtomicU64, Ordering};

use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};
use ts_aot_test_support::{check_generated_crate, run_generated_crate};

static NODE_COUNTER: AtomicU64 = AtomicU64::new(0);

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

fn node_output(label: &str, source: &str) -> std::process::Output {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_rd93_backend_{}_{}_{}",
        std::process::id(),
        label,
        counter
    ));
    std::fs::create_dir_all(&dir).expect("create the node fixture directory");
    let file = dir.join("fixture.ts");
    std::fs::write(&file, format!("{source}\nconsole.log(got());\n"))
        .expect("write the node fixture");
    let output = std::process::Command::new("node")
        .arg("--experimental-strip-types")
        .arg(&file)
        .output()
        .expect("run node --experimental-strip-types");
    let _ = std::fs::remove_dir_all(&dir);
    output
}

fn node_value(label: &str, source: &str) -> String {
    let output = node_output(label, source);
    assert!(
        output.status.success(),
        "{label}: node --experimental-strip-types must run the fixture;\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn string_main(package: &str) -> String {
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

fn assert_matches_node(label: &str, source: &str) -> String {
    let expected = node_value(label, source);
    let out = compile(source);
    assert!(
        !out.has_errors(),
        "{label}: the source must compile through the full pipeline; got {:?}",
        out.diagnostics
    );
    let rust = out
        .rust_source
        .expect("emit-crate must populate rust_source");
    check_generated_crate(label, &rust);
    let stdout = run_generated_crate(label, &rust, &string_main(label));
    let printed = stdout.lines().last().unwrap_or_default().trim().to_owned();
    assert_eq!(
        printed, expected,
        "{label}: `node --experimental-strip-types` v26.13.1 prints {expected}; the generated \
         crate printed `{printed}` with stdout:\n{stdout}"
    );
    rust
}

#[test]
fn json_stringify_aggregates_and_nullish_kinds_match_node() {
    const SOURCE: &str = r#"
type Nullable = string | null;
function nestedJson(x: Nullable | undefined): string { return JSON.stringify(x); }
export function got(): string {
  const xs: string[] = ["a", "b\"c\n"];
  const opt: Array<string | null> = ["x", null, "y"];
  const nestedNull: Nullable = null;
  const nestedUndef: Nullable | undefined = undefined;
  const undef: string | undefined = undefined;
  const nums: number[] = [1, 2.5];
  const flags: boolean[] = [true, false];
  const deep: number[][] = [[1], [2, 3]];
  let out = "";
  out = out + JSON.stringify(xs) + "|";
  out = out + JSON.stringify(opt) + "|";
  out = out + nestedJson(nestedNull) + "|";
  out = out + nestedJson(nestedUndef) + "|";
  out = out + JSON.stringify(undef) + "|";
  out = out + JSON.stringify(nums) + "|";
  out = out + JSON.stringify(flags) + "|";
  out = out + JSON.stringify(deep);
  return out;
}
"#;
    let rust = assert_matches_node("rd93_json_aggregates", SOURCE);
    let compact: String = rust.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        compact.contains("__ts_aot_json_stringify_string"),
        "aggregate stringification must use the string-aware helper, got:\n{rust}"
    );
    assert!(
        compact.contains("__ts_aot_string_concat"),
        "aggregate stringification must build the JSON text with the string helpers, got:\n{rust}"
    );
    assert!(
        !compact.contains("__ts_aot_json_stringify::<Option"),
        "an optional aggregate must not fall into the removed `Serialize` path, got:\n{rust}"
    );
    assert!(
        !compact.contains("__ts_aot_json_stringify::<ts_aot_runtime::Array"),
        "an array aggregate must not fall into the removed `Serialize` path, got:\n{rust}"
    );
    assert!(
        compact.contains("JsString::from(\"undefined\")"),
        "an absent `string | undefined` must stringify like JavaScript's undefined, got:\n{rust}"
    );
}

#[test]
fn string_method_undefined_and_optional_indices_match_node() {
    const SOURCE: &str = r#"
function charCode(s: string, i: number | undefined): string {
  return s.charCodeAt(i).toString();
}
function codePoint(s: string, i: number | undefined): string {
  const code = s.codePointAt(i) ?? -1;
  return code.toString();
}
function sub(s: string, i: number | undefined): string {
  return s.substring(i);
}
function sl(s: string, i: number | undefined): string {
  return s.slice(i);
}
export function got(): string {
  let out = "";
  out = out + "abc".substring(undefined) + "|";
  out = out + sub("abcdef", undefined) + "|";
  out = out + sub("abcdef", 2) + "|";
  out = out + sl("abcdef", undefined) + "|";
  out = out + sl("abcdef", -2) + "|";
  out = out + charCode("abc", undefined) + "|";
  out = out + charCode("abc", 1) + "|";
  out = out + codePoint("abc", undefined) + "|";
  out = out + codePoint("abc", 1);
  return out;
}
"#;
    let rust = assert_matches_node("rd93_string_indices", SOURCE);
    let compact: String = rust.chars().filter(|c| !c.is_whitespace()).collect();
    for helper in [
        "__ts_aot_string_substring_utf16",
        "__ts_aot_string_slice_utf16",
        "__ts_aot_string_char_code_at",
        "__ts_aot_string_code_point_at",
    ] {
        assert!(
            compact.contains(helper),
            "the index matrix must call {helper}, got:\n{rust}"
        );
    }
    assert!(
        !compact.contains("(()asi64)"),
        "an `undefined` index must lower to 0, not to a `()` cast, got:\n{rust}"
    );
    assert!(
        !compact.contains("(i)asi64"),
        "an optional index must be matched before the integer cast, got:\n{rust}"
    );
    assert!(
        compact.contains("None=>0_i64"),
        "an absent optional index must use JavaScript's ToInteger default of 0, got:\n{rust}"
    );
}

#[test]
fn string_method_to_string_arguments_and_defaults_match_node() {
    const SOURCE: &str = r#"
export function got(): string {
  let out = "";
  out = out + "e\u0301".normalize(undefined) + "|";
  out = out + "i".toLocaleUpperCase(undefined) + "|";
  out = out + "i".toLocaleUpperCase(["tr"]) + "|";
  out = out + "I".toLocaleLowerCase(["tr"]) + "|";
  out = out + "abc".indexOf(null).toString() + "|";
  out = out + "abc".indexOf(true).toString() + "|";
  out = out + "abc".indexOf("b").toString() + "|";
  out = out + "abc".indexOf(1e21).toString();
  return out;
}
"#;
    let rust = assert_matches_node("rd93_string_to_string_args", SOURCE);
    let compact: String = rust.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        compact.contains("JsString::from(\"NFC\")"),
        "an omitted normalize form must default to NFC, got:\n{rust}"
    );
    assert!(
        compact.contains("JsString::from(\"und\")"),
        "an omitted locale must default to the runtime's unknown locale, got:\n{rust}"
    );
    assert!(
        compact.contains("contents().first()"),
        "a `string[]` locale must read its first tag instead of Rust Display, got:\n{rust}"
    );
    assert!(
        compact.contains("__ts_aot_number_to_string"),
        "numeric string arguments must use JavaScript number formatting, got:\n{rust}"
    );
    assert!(
        !compact.contains(".to_string().as_str()"),
        "string arguments must not be converted with Rust Display, got:\n{rust}"
    );
}

#[test]
fn string_locals_survive_for_in_switch_and_throw() {
    const SOURCE: &str = r#"
export function got(): string {
  let s = "ab";
  for (const k in s) { }
  let t = "cd";
  switch (t) { case "cd": break; default: break; }
  let u = "ef";
  try { throw u; } catch { }
  return s + "|" + t + "|" + u;
}
"#;
    let rust = assert_matches_node("rd93_string_locals_consumed", SOURCE);
    let compact: String = rust.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        compact.contains("__ts_for_in_owner=s.clone()"),
        "the for-in owner must clone the string instead of moving it, got:\n{rust}"
    );
    assert!(
        !compact.contains("__ts_for_in_owner=s;"),
        "the for-in owner must not move a string that is read later, got:\n{rust}"
    );
    assert!(
        !compact.contains("__switch_disc_1=s;"),
        "the switch discriminator must not move a string that is read later, got:\n{rust}"
    );
    assert!(
        compact.contains("CaughtValue::from(u.clone())"),
        "a thrown string local must be cloned into the panic payload, got:\n{rust}"
    );
}

#[test]
fn promise_and_generator_string_values_compile_and_run() {
    const SOURCE: &str = r#"
export async function value(): Promise<string> { return "x"; }
export function* strings(s: string): Generator<string> { yield s; }
export function got(): string {
  let n = 0;
  for (const v of strings("ab")) { n = n + v.length; }
  return n.toString();
}
"#;
    let rust = assert_matches_node("rd93_promise_generator_string", SOURCE);
    let compact: String = rust.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        compact.contains("Promise<ts_aot_runtime::JsString>"),
        "a promise of string must keep the owned string type, got:\n{rust}"
    );
    assert!(
        compact.contains("Generator<ts_aot_runtime::JsString>"),
        "a generator of string must keep the owned string item type, got:\n{rust}"
    );
    assert!(
        compact.contains("__ts_aot_promise_resolve_value::<ts_aot_runtime::JsString>"),
        "an owned string must resolve into a promise, got:\n{rust}"
    );
    assert!(
        compact.contains("__ts_aot_generator_new"),
        "the string generator must emit the generator constructor, got:\n{rust}"
    );
}

#[test]
fn weak_ref_self_capture_escape_is_refused_after_field_taint() {
    const SOURCE: &str = r"
class H { f: () => number = (): number => 0; }
class C {
  x: number = 3;
  m(): WeakRef<H> {
    const h = new H();
    h.f = (): number => this.x;
    const wr: WeakRef<H> = new WeakRef(h);
    return wr;
  }
  d(): H {
    const h = new H();
    h.f = (): number => this.x;
    const wr: WeakRef<H> = new WeakRef(h);
    const back: H = wr.deref();
    return back;
  }
}
";
    let out = compile(SOURCE);
    assert!(
        out.has_errors(),
        "a WeakRef that retains a closure capturing `this` must not escape the method; got {:?}",
        out.diagnostics
    );
    assert!(
        out.rust_source.is_none(),
        "a refused escaping `this` capture must not emit Rust; got:\n{}",
        out.rust_source.unwrap_or_default()
    );
    assert!(
        out.diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code.as_str() == "E0513"),
        "the escaping `this` capture must be refused with E0513; got {:?}",
        out.diagnostics
    );
}

#[test]
fn weak_ref_deref_used_in_place_still_compiles_and_runs() {
    const SOURCE: &str = r"
class H { f: () => number = (): number => 0; }
class E {
  x: number = 3;
  m(): string {
    const h = new H();
    h.f = (): number => this.x;
    const wr: WeakRef<H> = new WeakRef(h);
    const back: H = wr.deref();
    return back.f().toString();
  }
}
export function got(): string {
  const e = new E();
  return e.m();
}
";
    assert_matches_node("rd93_weak_ref_deref_in_place", SOURCE);
}

#[test]
fn generic_weak_set_and_weak_ref_signatures_are_dropped() {
    const SOURCE: &str = r"
class Box<T> { v: T; constructor(v: T) { this.v = v; } }
export function f<T>(w: WeakRef<Box<T>>): number { return 1; }
export function g<T>(w: WeakSet<Box<T>>): number { return 1; }
";
    let out = compile(SOURCE);
    assert!(
        !out.has_errors(),
        "dropping generic weak signatures must not fail emission; got {:?}",
        out.diagnostics
    );
    let rust = out
        .rust_source
        .expect("emit-crate must populate rust_source");
    assert!(
        !rust.contains("Box"),
        "a signature reaching a generic struct through WeakSet/WeakRef must not reference the \
         unemitted struct, got:\n{rust}"
    );
    assert!(
        !rust.contains("fn f "),
        "a function whose WeakRef target reaches a generic struct must be dropped, got:\n{rust}"
    );
    assert!(
        !rust.contains("fn g "),
        "a function whose WeakSet key reaches a generic struct must be dropped, got:\n{rust}"
    );
    check_generated_crate("rd93_generic_weak_signatures", &rust);
}
