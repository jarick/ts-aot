use std::fmt::Write as _;
use std::sync::atomic::{AtomicU64, Ordering};

use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};
use ts_aot_test_support::{check_generated_crate, run_generated_crate, run_generated_crate_output};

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

fn node_output(label: &str, source: &str) -> std::process::Output {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_rd88_node_{}_{}_{}",
        std::process::id(),
        label,
        counter
    ));
    std::fs::create_dir_all(&dir).expect("create the node fixture directory");
    let _directory = NodeFixtureDirectory(dir.clone());
    let file = dir.join("fixture.ts");
    std::fs::write(&file, format!("{source}\nconsole.log(got());\n"))
        .expect("write the node fixture");
    std::process::Command::new("node")
        .arg("--experimental-strip-types")
        .arg(&file)
        .output()
        .expect("run node --experimental-strip-types")
}

fn sync_main(package: &str) -> String {
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\nstruct NoHost;\nimpl Host for NoHost {{}}\n\n\
         fn main() {{\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    \
         println!(\"{{}}\", {package}::got(&ctx).to_std_string_lossy());\n}}\n"
    )
}

fn matrix_source() -> String {
    let values = [
        "0",
        "-0",
        "1",
        "-1",
        "1.5",
        "0.1 + 0.2",
        "1e21",
        "1e-7",
        "123456789012345680000",
        "nan()",
        "inf()",
        "negInf()",
        "5e-324",
        "1.7976931348623157e308",
    ];
    let mut body = String::new();
    for (index, value) in values.iter().enumerate() {
        writeln!(
            body,
            "  out = out + \"v{index}|toString|\" + ({value}).toString() + \"\\n\";"
        )
        .expect("write to String");
        for digits in 0..=6 {
            writeln!(
                body,
                "  out = out + \"v{index}|toFixed({digits})|\" + ({value}).toFixed({digits}) + \
                 \"\\n\";"
            )
            .expect("write to String");
        }
        writeln!(
            body,
            "  out = out + \"v{index}|toExponential|\" + ({value}).toExponential() + \"\\n\";"
        )
        .expect("write to String");
        for digits in 0..=6 {
            writeln!(
                body,
                "  out = out + \"v{index}|toExponential({digits})|\" + \
                 ({value}).toExponential({digits}) + \"\\n\";"
            )
            .expect("write to String");
        }
        for precision in 1..=6 {
            writeln!(
                body,
                "  out = out + \"v{index}|toPrecision({precision})|\" + \
                 ({value}).toPrecision({precision}) + \"\\n\";"
            )
            .expect("write to String");
        }
    }
    format!(
        "function nan(): number {{ return 0 / 0; }}\n\
         function inf(): number {{ return 1 / 0; }}\n\
         function negInf(): number {{ return -1 / 0; }}\n\
         export function got(): string {{\n\
         let out: string = \"\";\n{body}return out;\n}}\n"
    )
}

#[test]
fn number_formatting_matrix_matches_node() {
    let source = matrix_source();
    let node = node_output("rd88_number_format", &source);
    assert!(
        node.status.success(),
        "the node oracle must evaluate the matrix:\n{}",
        String::from_utf8_lossy(&node.stderr)
    );
    let node_text = String::from_utf8_lossy(&node.stdout).trim().to_owned();
    let output = compile(&source);
    assert!(
        !output.has_errors(),
        "the matrix must compile through the full pipeline; got {:?}",
        output.diagnostics
    );
    let rust = output
        .rust_source
        .expect("emit-crate must populate rust_source");
    for helper in [
        "__ts_aot_number_to_string",
        "__ts_aot_number_to_fixed",
        "__ts_aot_number_to_exponential",
        "__ts_aot_number_to_precision",
    ] {
        assert!(
            rust.contains(helper),
            "the matrix must call {helper}; got:\n{rust}"
        );
    }
    check_generated_crate("rd88_number_format", &rust);
    let stdout = run_generated_crate(
        "rd88_number_format",
        &rust,
        &sync_main("rd88_number_format"),
    );
    assert_eq!(
        stdout.trim(),
        node_text,
        "the generated crate must print what node prints"
    );
}

#[test]
fn radix_fractional_non_power_of_two_matches_node() {
    let source = "export function got(): string { return (0.5).toString(3) + \"|\" + \
                  (1234.5).toString(3) + \"|\" + (123.456).toString(7) + \"|\" + \
                  (1e-7).toString(3) + \"|\" + (1e21).toString(16); }";
    let node = node_output("rd88_radix_fraction", source);
    assert!(
        node.status.success(),
        "the node oracle must evaluate the radix matrix:\n{}",
        String::from_utf8_lossy(&node.stderr)
    );
    let node_text = String::from_utf8_lossy(&node.stdout).trim().to_owned();
    let output = compile(source);
    assert!(
        !output.has_errors(),
        "the radix matrix must compile; got {:?}",
        output.diagnostics
    );
    let rust = output
        .rust_source
        .expect("emit-crate must populate rust_source");
    check_generated_crate("rd88_radix_fraction", &rust);
    let stdout = run_generated_crate(
        "rd88_radix_fraction",
        &rust,
        &sync_main("rd88_radix_fraction"),
    );
    assert_eq!(stdout.trim(), node_text, "the crate must match node");
}

#[test]
fn radix_large_integer_non_power_of_two_diverges_from_node() {
    let source = "export function got(): string { return (1e21).toString(3) + \"|\" + \
                  (1e21).toString(7); }";
    let node = node_output("rd88_radix_large", source);
    assert!(
        node.status.success(),
        "the node oracle must evaluate the large radix fixture:\n{}",
        String::from_utf8_lossy(&node.stderr)
    );
    let node_text = String::from_utf8_lossy(&node.stdout).trim().to_owned();
    assert_eq!(
        node_text, "100010202110111202020110202012022200000000000|5135235413265003022600000",
        "node uses shortest significant digits followed by zero padding"
    );
    let output = compile(source);
    assert!(
        !output.has_errors(),
        "the large radix fixture must compile; got {:?}",
        output.diagnostics
    );
    let rust = output
        .rust_source
        .expect("emit-crate must populate rust_source");
    check_generated_crate("rd88_radix_large", &rust);
    let stdout = run_generated_crate("rd88_radix_large", &rust, &sync_main("rd88_radix_large"));
    let aot_text = stdout.trim();
    assert_eq!(
        aot_text, "100010202110111202020110202012022202010121001|5135235413265003022550266",
        "the AOT runtime prints the exact base-3/base-7 expansion instead of node's shortest digits"
    );
    assert_ne!(
        aot_text, node_text,
        "this documented divergence is implementation-defined for non-power-of-two radices"
    );
}

#[test]
fn non_finite_formatting_keeps_node_validation_order() {
    for (label, expression, expected) in [
        ("rd88_nan_exp_101", "nan().toExponential(101)", "NaN"),
        ("rd88_inf_prec_0", "inf().toPrecision(0)", "Infinity"),
        (
            "rd88_neg_inf_prec_101",
            "negInf().toPrecision(101)",
            "-Infinity",
        ),
        ("rd88_nan_prec_negative", "nan().toPrecision(-1)", "NaN"),
    ] {
        let source = format!(
            "function nan(): number {{ return 0 / 0; }}\n\
             function inf(): number {{ return 1 / 0; }}\n\
             function negInf(): number {{ return -1 / 0; }}\n\
             export function got(): string {{ return {expression}; }}"
        );
        let node = node_output(label, &source);
        assert!(
            node.status.success(),
            "{label}: node must evaluate the fixture:\n{}",
            String::from_utf8_lossy(&node.stderr)
        );
        let node_text = String::from_utf8_lossy(&node.stdout).trim().to_owned();
        assert_eq!(
            node_text, expected,
            "{label}: the node oracle documents the value"
        );
        let output = compile(&source);
        assert!(
            !output.has_errors(),
            "{label}: the source must compile; got {:?}",
            output.diagnostics
        );
        let rust = output
            .rust_source
            .expect("emit-crate must populate rust_source");
        check_generated_crate(label, &rust);
        let stdout = run_generated_crate(label, &rust, &sync_main(label));
        assert_eq!(
            stdout.trim(),
            node_text,
            "{label}: the crate must match node"
        );
    }
}

#[test]
fn out_of_range_digit_arguments_abort_with_range_error() {
    for (label, expression, message) in [
        (
            "rd88_fixed_101",
            "(1).toFixed(101)",
            "RangeError: toFixed() digits argument must be between 0 and 100",
        ),
        (
            "rd88_fixed_negative",
            "(1).toFixed(-1)",
            "RangeError: toFixed() digits argument must be between 0 and 100",
        ),
        (
            "rd88_exp_101",
            "(1).toExponential(101)",
            "RangeError: toExponential() argument must be between 0 and 100",
        ),
        (
            "rd88_exp_negative",
            "(1).toExponential(-1)",
            "RangeError: toExponential() argument must be between 0 and 100",
        ),
        (
            "rd88_prec_0",
            "(1).toPrecision(0)",
            "RangeError: toPrecision() argument must be between 1 and 100",
        ),
        (
            "rd88_prec_101",
            "(1).toPrecision(101)",
            "RangeError: toPrecision() argument must be between 1 and 100",
        ),
        (
            "rd88_radix_1",
            "(1).toString(1)",
            "RangeError: toString() radix argument must be between 2 and 36",
        ),
        (
            "rd88_radix_37",
            "(1).toString(37)",
            "RangeError: toString() radix argument must be between 2 and 36",
        ),
        (
            "rd88_nan_fixed_101",
            "nan().toFixed(101)",
            "RangeError: toFixed() digits argument must be between 0 and 100",
        ),
    ] {
        let source = format!(
            "function nan(): number {{ return 0 / 0; }}\n\
             export function got(): string {{ return {expression}; }}"
        );
        let node = node_output(label, &source);
        assert!(
            !node.status.success(),
            "{label}: node must reject the out-of-range argument"
        );
        let node_stderr = String::from_utf8_lossy(&node.stderr);
        assert!(
            node_stderr.contains(message),
            "{label}: node must report {message:?};\n{node_stderr}"
        );
        let output = compile(&source);
        assert!(
            !output.has_errors(),
            "{label}: the source must compile; got {:?}",
            output.diagnostics
        );
        let rust = output
            .rust_source
            .expect("emit-crate must populate rust_source");
        check_generated_crate(label, &rust);
        let generated = run_generated_crate_output(label, &rust, &sync_main(label));
        assert!(
            !generated.status.success(),
            "{label}: the generated crate must abort"
        );
        let stderr = String::from_utf8_lossy(&generated.stderr);
        assert!(
            stderr.contains(message),
            "{label}: the abort must report {message:?};\n{stderr}"
        );
    }
}
