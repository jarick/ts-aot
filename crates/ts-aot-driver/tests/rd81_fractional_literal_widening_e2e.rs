use std::fmt::Write as _;
use std::sync::atomic::{AtomicU64, Ordering};

use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};
use ts_aot_test_support::{check_generated_crate, run_generated_crate};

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
        "must compile through the full pipeline; got {:?}",
        out.diagnostics
    );
    out.rust_source
        .expect("emit-crate must populate rust_source")
}

fn node_lines(label: &str, script: &str) -> Vec<String> {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_rd81_{}_{}_{}",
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

const LITERAL_WIDENING_SOURCE: &str = r"
let widened = 1;
widened = 2.5;
let kept = 1;
kept = 3;
export function gotWidened(): number { return widened; }
export function gotKept(): number { return kept; }
";

const LITERAL_WIDENING_JS: &str = r"
var widened = 1;
widened = 2.5;
var kept = 1;
kept = 3;
function gotWidened() { return widened; }
function gotKept() { return kept; }
console.log(String(gotWidened()));
console.log(String(gotKept()));
";

#[test]
fn a_fractional_literal_reassignment_widens_an_unannotated_module_level_let() {
    let expected = node_lines("rd81_literal_widening", LITERAL_WIDENING_JS);
    assert_eq!(
        expected,
        vec!["2.5", "3"],
        "node must evaluate the JavaScript counterpart"
    );
    let rust = rust_of(LITERAL_WIDENING_SOURCE);
    let flat: String = rust.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        flat.contains("staticmutwidened:f64"),
        "an unannotated module-level `let` reassigned to a fractional literal must widen to f64; \
         got:\n{rust}"
    );
    assert!(
        !flat.contains("2.5asi64"),
        "the fractional literal must reach the widened place as f64, not through a truncating \
         conversion; got:\n{rust}"
    );
    assert!(
        flat.contains("staticmutkept:i64"),
        "an unannotated module-level `let` reassigned to an integer literal must keep i64; \
         got:\n{rust}"
    );
    assert!(
        !flat.contains("kept:f64"),
        "an integer literal must never widen the place it is assigned to; got:\n{rust}"
    );
    check_generated_crate("rd81_literal_widening", &rust);
    let mut body = String::new();
    let _ = writeln!(
        body,
        "    rd81_literal_widening::__ts_aot_dispatch_ts_aot_tla_main(&ctx, &[]);"
    );
    let _ = writeln!(
        body,
        "    println!(\"{{}}\", rd81_literal_widening::gotWidened(&ctx));"
    );
    let _ = writeln!(
        body,
        "    println!(\"{{}}\", rd81_literal_widening::gotKept(&ctx));"
    );
    let stdout = run_generated_crate("rd81_literal_widening", &rust, &preamble(&body));
    let printed: Vec<String> = stdout.lines().map(|line| line.trim().to_owned()).collect();
    assert_eq!(
        printed, expected,
        "the widened and the integer module-level places must print the node values once \
         __tla_main has run"
    );
}
