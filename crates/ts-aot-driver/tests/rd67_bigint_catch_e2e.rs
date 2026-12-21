use std::fmt::Write as _;
use std::sync::atomic::{AtomicU64, Ordering};

use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};
use ts_aot_test_support::run_generated_crate;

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

fn rust_of(source: &str) -> String {
    let out = compile(source);
    assert!(
        !out.has_errors(),
        "the source must compile through the full pipeline; got {:?}",
        out.diagnostics
    );
    out.rust_source
        .expect("emit-crate must populate rust_source")
}

fn normalized(rust: &str) -> String {
    rust.chars().filter(|c| !c.is_whitespace()).collect()
}

fn node_lines(label: &str, script: &str) -> Vec<String> {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_rd67_{}_{}_{}",
        std::process::id(),
        label,
        counter
    ));
    std::fs::create_dir_all(&dir).expect("create the node fixture directory");
    let _directory = NodeFixtureDirectory(dir.clone());
    let file = dir.join("fixture.mjs");
    std::fs::write(&file, script).expect("write the node fixture");
    let output = std::process::Command::new("node")
        .arg(&file)
        .output()
        .expect("run node");
    assert!(
        output.status.success(),
        "{label}: node must run the JavaScript fixture;\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|line| line.trim().to_owned())
        .collect()
}

fn preamble(body: &str) -> String {
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\nstruct NoHost;\nimpl Host for NoHost {{}}\n\n\
         fn main() {{\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n{body}}}\n"
    )
}

fn aot_lines(package: &str, rust: &str, body: &str) -> Vec<String> {
    let stdout = run_generated_crate(package, rust, &preamble(body));
    stdout.lines().map(|line| line.trim().to_owned()).collect()
}

type BigIntCatchCase = (&'static str, &'static str, &'static str, &'static str);

const BIGINT_CATCH_CASES: &[BigIntCatchCase] = &[
    ("rd67_bigint_catch_from_number", "42", "42", "42"),
    ("rd67_bigint_catch_from_hex_string", "\"0x10\"", "16", "16"),
    ("rd67_bigint_catch_from_boolean", "true", "1", "1"),
    ("rd67_bigint_catch_from_fraction", "1.5", "42", "42"),
];

const REFUSAL_SENTINEL: &str = "42n";

fn bigint_catch_source() -> String {
    let mut source = String::new();
    for (label, thrown, _, _) in BIGINT_CATCH_CASES {
        let _ = writeln!(
            source,
            "export function {label}(): bigint {{ try {{ try {{ throw {thrown}; }} catch (e: bigint) {{ return e; }} }} catch (err) {{ return {REFUSAL_SENTINEL}; }} }}"
        );
    }
    source
}

fn bigint_catch_node_script() -> String {
    let mut script = String::new();
    for (label, thrown, _, _) in BIGINT_CATCH_CASES {
        let _ = writeln!(
            script,
            "function {label}() {{ try {{ try {{ throw {thrown}; }} catch (e) {{ return BigInt(e); }} }} catch (err) {{ return {REFUSAL_SENTINEL}; }} }}"
        );
    }
    for (label, _, _, _) in BIGINT_CATCH_CASES {
        let _ = writeln!(script, "console.log(String({label}()));");
    }
    script
}

fn aot_body() -> String {
    let mut body = String::new();
    for (label, _, _, _) in BIGINT_CATCH_CASES {
        let _ = writeln!(
            body,
            "    println!(\"{{}}\", ts_aot_runtime::__ts_aot_bigint_to_string(&rd67bc::{label}(&ctx), None));"
        );
    }
    body
}

#[test]
fn a_bigint_typed_catch_binding_converts_the_payload_like_javascript() {
    let rust = rust_of(&bigint_catch_source());
    let compact = normalized(&rust);
    assert!(
        compact.contains("__ts_aot_catch_typed::<ts_aot_runtime::BigIntHandle>"),
        "a bigint-typed catch must recover the payload through the converting helper; rust:\n{rust}"
    );
    assert!(
        compact.contains("__ts_aot_caught_to::<ts_aot_runtime::BigIntHandle>"),
        "a bigint-typed catch must fall back to the JavaScript conversion; rust:\n{rust}"
    );
    let aot = aot_lines("rd67bc", &rust, &aot_body());
    let node = node_lines("rd67_bigint_catch", &bigint_catch_node_script());
    assert_eq!(
        aot, node,
        "the generated crate must print what node prints for `BigInt(e)` on each thrown shape: a \
         thrown number converts exactly (42), the string \"0x10\" is parsed as an integer literal \
         (16), a boolean converts to 1n (1), and a fractional number is refused the way node's \
         `BigInt(1.5)` RangeError is, so the enclosing handler returns the 42n sentinel"
    );
}

#[test]
fn the_bigint_typed_catch_arm_reports_each_converted_shape() {
    let rust = rust_of(&bigint_catch_source());
    let aot = aot_lines("rd67bc", &rust, &aot_body());
    let expected: Vec<String> = BIGINT_CATCH_CASES
        .iter()
        .map(|(_, _, _, expected)| (*expected).to_owned())
        .collect();
    assert_eq!(
        aot, expected,
        "the bigint-typed catch arm must convert a thrown number, parse an integer string, convert \
         a boolean, and refuse a fractional number; rust:\n{rust}"
    );
}
