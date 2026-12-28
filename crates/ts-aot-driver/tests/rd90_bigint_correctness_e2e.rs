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

fn node_lines(label: &str, script: &str) -> Vec<String> {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_rd90_{}_{}_{}",
        std::process::id(),
        label,
        counter
    ));
    std::fs::create_dir_all(&dir).expect("create the node fixture directory");
    let _directory = NodeFixtureDirectory(dir.clone());
    let file = dir.join("fixture.mjs");
    std::fs::write(&file, script).expect("write the node fixture");
    let output = std::process::Command::new("node")
        .arg("--experimental-strip-types")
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

const CASES: &[(&str, &str)] = &[
    ("shift_shr_huge", "1n >> (2n ** 100n)"),
    ("shift_shl_huge", "1n << (2n ** 100n)"),
    ("shift_neg_shr_huge", "(-1n) >> (2n ** 100n)"),
    ("shift_shl_neg_huge", "1n << -(2n ** 100n)"),
    ("shift_zero_shl_huge", "0n << (2n ** 100n)"),
    ("shift_shr_1000", "42n >> 1000n"),
    ("shift_shl_3", "42n << 3n"),
    ("pow_zero", "0n ** 5n"),
    ("pow_one_huge", "1n ** (2n ** 100n)"),
    ("pow_neg_one", "(-1n) ** 3n"),
    ("pow_two_ten", "2n ** 10n"),
    ("pow_two_zero", "2n ** 0n"),
    ("bigint_five", "BigInt(5)"),
    ("bigint_neg_five", "BigInt(-5)"),
    ("bigint_zero", "BigInt(0)"),
    ("bigint_neg_zero", "BigInt(-0)"),
    ("bigint_fraction", "BigInt(2.5)"),
    ("bigint_nan", "BigInt(NaN)"),
    ("bigint_infinity", "BigInt(Infinity)"),
    ("bigint_1e21", "BigInt(1e21)"),
    ("bigint_large_int", "BigInt(9007199254740993)"),
    ("as_int_255", "BigInt.asIntN(8, 255n)"),
    ("as_int_128", "BigInt.asIntN(8, 128n)"),
    ("as_int_zero", "BigInt.asIntN(0, 5n)"),
    ("as_uint_neg_one", "BigInt.asUintN(8, -1n)"),
    ("as_uint_zero", "BigInt.asUintN(0, 5n)"),
    ("as_int_64_min", "BigInt.asIntN(64, -(2n ** 63n))"),
    ("as_int_non_number_bits", "BigInt.asIntN(8n, 5n)"),
    ("as_int_negative_bits", "BigInt.asIntN(-1, 5n)"),
];

fn source() -> String {
    let mut source = String::new();
    for (label, expr) in CASES {
        let _ = writeln!(
            source,
            "export function {label}(): bigint {{ return {expr}; }}"
        );
    }
    source
}

fn node_script() -> String {
    let mut script = String::new();
    for (label, expr) in CASES {
        let _ = writeln!(script, "function {label}() {{ return {expr}; }}");
        let _ = writeln!(
            script,
            "try {{ console.log(String({label}())); }} catch (e) {{ console.log(e.name); }}"
        );
    }
    script
}

fn aot_body() -> String {
    let mut body = String::new();
    for (label, _) in CASES {
        let _ = writeln!(
            body,
            "    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| rd90bc::{label}(&ctx)));"
        );
        let _ = writeln!(
            body,
            "    match result {{ Ok(value) => println!(\"{{}}\", ts_aot_runtime::__ts_aot_bigint_to_string(&value, None)), Err(payload) => println!(\"{{}}\", payload.downcast_ref::<String>().and_then(|message| message.split(':').next()).unwrap_or(\"Error\")), }}"
        );
    }
    body
}

#[test]
fn bigint_shift_pow_number_and_as_n_match_node() {
    let rust = rust_of(&source());
    let aot = aot_lines("rd90bc", &rust, &aot_body());
    let node = node_lines("rd90bc", &node_script());
    assert_eq!(
        aot, node,
        "the generated crate must print what node prints for each BigInt case; rust:\n{rust}"
    );
}

#[test]
fn pow_above_the_node_size_limit_throws_in_both_implementations() {
    let source = "export function powHuge(): bigint { return 2n ** 1073741824n; }";
    let rust = rust_of(source);
    let aot = aot_lines(
        "rd90ph",
        &rust,
        "    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| rd90ph::powHuge(&ctx)));\n    match result { Ok(value) => println!(\"{}\", ts_aot_runtime::__ts_aot_bigint_to_string(&value, None)), Err(payload) => println!(\"{}\", payload.downcast_ref::<String>().map(String::as_str).unwrap_or(\"Error\")), }\n",
    );
    assert_eq!(
        aot,
        vec!["RangeError: Maximum BigInt size exceeded".to_owned()]
    );
    let node = node_lines(
        "rd90ph",
        "try { const value = 2n ** 1073741824n; if (typeof value === \"bigint\") console.log(\"ok\"); } catch (e) { console.log(e.name); }\n",
    );
    assert_eq!(node, vec!["RangeError".to_owned()]);
}
