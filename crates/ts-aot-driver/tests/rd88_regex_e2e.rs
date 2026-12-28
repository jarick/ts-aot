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

fn node_source_output(label: &str, source: &str) -> std::process::Output {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_rd88_regex_node_{}_{}_{}",
        std::process::id(),
        label,
        counter
    ));
    std::fs::create_dir_all(&dir).expect("create the node fixture directory");
    let _directory = NodeFixtureDirectory(dir.clone());
    let file = dir.join("fixture.ts");
    std::fs::write(&file, source).expect("write the node fixture");
    std::process::Command::new("node")
        .arg("--experimental-strip-types")
        .arg(&file)
        .output()
        .expect("run node --experimental-strip-types")
}

fn node_output(label: &str, source: &str) -> std::process::Output {
    node_source_output(label, &format!("{source}\nconsole.log(got());\n"))
}

const REGEX_LITERAL_SOURCE: &str = r#"
export function got(): string {
  /a(b)c/;
  /x{2,3}/;
  /\d+/;
  /./s;
  /^a/m;
  /a/i;
  /a(?=b)/;
  /(?<=a)b/;
  /(\w)\1/;
  /\u{1F600}/u;
  /[[a][b]]/v;
  /a/d;
  return "ok";
}
"#;

const REGEX_LITERAL_CALLS: &[(&str, &str)] = &[
    ("a(b)c", ""),
    ("x{2,3}", ""),
    (r"\d+", ""),
    (".", "s"),
    ("^a", "m"),
    ("a", "i"),
    ("a(?=b)", ""),
    ("(?<=a)b", ""),
    (r"(\w)\1", ""),
    (r"\u{1F600}", "u"),
    ("[[a][b]]", "v"),
    ("a", "d"),
];

fn sync_main(package: &str) -> String {
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\nstruct NoHost;\nimpl Host for NoHost {{}}\n\n\
         fn main() {{\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    \
         println!(\"{{}}\", {package}::got(&ctx).to_std_string_lossy());\n}}\n"
    )
}

fn emitted(label: &str, source: &str) -> String {
    let output = compile(source);
    assert!(
        !output.has_errors(),
        "{label}: the source must compile; got {:?}",
        output.diagnostics
    );
    output
        .rust_source
        .expect("emit-crate must populate rust_source")
}

fn compact_rust(source: &str) -> String {
    source.split_whitespace().collect()
}

fn regex_call(pattern: &str, flags: &str) -> String {
    format!("__ts_aot_regex_new({pattern:?},{flags:?})")
}

#[test]
fn regex_literals_emit_pattern_and_flags_into_runtime_calls() {
    let node = node_output("rd88_regex_literals", REGEX_LITERAL_SOURCE);
    assert!(
        node.status.success(),
        "the node oracle must evaluate the regex literals:\n{}",
        String::from_utf8_lossy(&node.stderr)
    );
    let node_text = String::from_utf8_lossy(&node.stdout).trim().to_owned();
    let rust = emitted("rd88_regex_literals", REGEX_LITERAL_SOURCE);
    let compact = compact_rust(&rust);
    assert_eq!(
        compact.matches("__ts_aot_regex_new(").count(),
        REGEX_LITERAL_CALLS.len(),
        "the generated crate must construct every regex literal through the runtime"
    );
    for (pattern, flags) in REGEX_LITERAL_CALLS {
        let call = regex_call(pattern, flags);
        assert!(
            compact.contains(&call),
            "the generated crate must emit {call} with both the pattern and flag literals"
        );
    }
    check_generated_crate("rd88_regex_literals", &rust);
    let stdout = run_generated_crate(
        "rd88_regex_literals",
        &rust,
        &sync_main("rd88_regex_literals"),
    );
    assert_eq!(
        stdout.trim(),
        node_text,
        "the crate must print what node prints"
    );
}

#[test]
fn invalid_regex_literal_pattern_reports_syntax_error() {
    let source = "export function got(): string {\n  /(unclosed/;\n  return \"ok\";\n}\n";
    let node = node_source_output("rd88_regex_invalid_pattern", source);
    assert!(
        !node.status.success(),
        "node must reject the invalid regex literal"
    );
    assert!(
        String::from_utf8_lossy(&node.stderr).contains("SyntaxError"),
        "node must report SyntaxError;\n{}",
        String::from_utf8_lossy(&node.stderr)
    );
    let rust = emitted("rd88_regex_invalid_pattern", source);
    let call = regex_call("(unclosed", "");
    assert!(
        compact_rust(&rust).contains(&call),
        "the generated crate must pass the literal pattern to the runtime"
    );
    check_generated_crate("rd88_regex_invalid_pattern", &rust);
    let generated = run_generated_crate_output(
        "rd88_regex_invalid_pattern",
        &rust,
        &sync_main("rd88_regex_invalid_pattern"),
    );
    assert!(
        !generated.status.success(),
        "the generated crate must abort on the invalid pattern"
    );
    assert!(
        String::from_utf8_lossy(&generated.stderr).contains("SyntaxError"),
        "the abort must report SyntaxError;\n{}",
        String::from_utf8_lossy(&generated.stderr)
    );
}

#[test]
fn invalid_regex_literal_flag_is_rejected_at_compile_time() {
    let source = "export function got(): string {\n  /a/x;\n  return \"ok\";\n}\n";
    let node = node_source_output("rd88_regex_invalid_flag", source);
    assert!(
        !node.status.success(),
        "node must reject the invalid regex flag"
    );
    assert!(
        String::from_utf8_lossy(&node.stderr).contains("SyntaxError"),
        "node must report SyntaxError;\n{}",
        String::from_utf8_lossy(&node.stderr)
    );
    let output = compile(source);
    assert!(
        output.has_errors(),
        "the compiler must reject the invalid regex flag; got {:?}",
        output.diagnostics
    );
    assert!(
        output
            .diagnostics
            .errors()
            .any(|diagnostic| diagnostic.message.contains("flag")),
        "the compiler must report the invalid flag while parsing the literal; got {:?}",
        output.diagnostics
    );
}
