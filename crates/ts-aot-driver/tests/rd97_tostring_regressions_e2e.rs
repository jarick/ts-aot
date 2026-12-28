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
        "ts_aot_rd97_tostring_{}_{}_{}",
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
fn template_literals_and_string_methods_convert_like_node() {
    const SOURCE: &str = r#"
class Boxed {
  toString(): string {
    return "boxed";
  }
}
function voidOnly(): void {}
export function got(): string {
  let out = "";
  out = out + `${voidOnly()}` + "|";
  const obj = { toString: function() { return "obj"; } };
  out = out + `${obj}` + "|";
  const numeric = { valueOf: function() { return 7; }, toString: null };
  out = out + `${numeric}` + "|";
  const big = { toString: function() { return 0n; } };
  out = out + `${big}` + "|";
  out = out + `${({})}` + "|";
  out = out + `${["foo", "bar"]}` + "|";
  const empty: string[] = [];
  out = out + `${empty}` + "|";
  out = out + `${new Boxed()}` + "|";
  try {
    out = out + "aaaa".indexOf("aa", 0n).toString();
  } catch {
    out = out + "bigint" + "|";
  }
  out = out + "aaaa".indexOf("aa", "1").toString() + "|";
  out = out + "aaaa".indexOf("aa", [1]).toString();
  return out;
}
"#;
    let rust = assert_matches_node("rd97_tostring_shapes", SOURCE);
    let compact: String = rust.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        compact.contains("CannotconvertaBigIntvaluetoanumber"),
        "a BigInt index conversion must throw the ToNumber TypeError, got:\n{rust}"
    );
    assert!(
        rust.contains("[object Object]"),
        "a plain object must stringify as `[object Object]`, got:\n{rust}"
    );
    assert!(
        compact.contains("__ts_aot_string_concat"),
        "array and template stringification must build JsString values through the runtime, \
         got:\n{rust}"
    );
    assert!(
        !rust.contains(".to_string().as_str()"),
        "template and string method conversions must not fall back to Rust Display, got:\n{rust}"
    );
}
