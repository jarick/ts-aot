use std::sync::atomic::{AtomicU64, Ordering};

use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};
use ts_aot_test_support::{run_generated_crate, run_generated_crate_output};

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

fn normalized(rust: &str) -> String {
    rust.chars().filter(|c| !c.is_whitespace()).collect()
}

fn node_stdout(label: &str, source: &str, prints: &[&str]) -> String {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_rd53_annotated_{}_{}_{}",
        std::process::id(),
        label,
        counter
    ));
    std::fs::create_dir_all(&dir).expect("create the node fixture directory");
    let _directory = NodeFixtureDirectory(dir.clone());
    let file = dir.join("fixture.ts");
    let mut tail = String::new();
    for call in prints {
        tail.push_str("console.log(String(");
        tail.push_str(call);
        tail.push_str("));\n");
    }
    std::fs::write(&file, format!("{source}\n{tail}")).expect("write the node fixture");
    let output = std::process::Command::new("node")
        .arg("--experimental-strip-types")
        .arg(&file)
        .output()
        .expect("run node --experimental-strip-types");
    assert!(
        output.status.success(),
        "{label}: node --experimental-strip-types must run the fixture;\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn runtime_main(body: &str) -> String {
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\nstruct NoHost;\nimpl Host for NoHost {{}}\n\n\
         fn main() {{\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n{body}}}\n"
    )
}

const ANNOTATED_LOCAL_SOURCE: &str = "
function half(): number { return 0.5; }
export function got(): i64 { let s: i64 = 0; s = half(); return s; }
";

#[test]
fn an_annotated_integer_local_keeps_its_declared_type_and_narrows_the_float_write() {
    let rust = rust_of(ANNOTATED_LOCAL_SOURCE);
    let flat = normalized(&rust);
    assert!(
        flat.contains("letmuts:i64=0;"),
        "the local was declared `s: i64`, so the widening pass must keep the declared Rust \
         type; got:\n{rust}"
    );
    assert!(
        flat.contains("half(__ctx)asi64"),
        "a computed float written into the declared `i64` place keeps the existing dialect \
         narrowing, spelled with an explicit `as i64`; got:\n{rust}"
    );
    let expected = node_stdout("local", ANNOTATED_LOCAL_SOURCE, &["got()"]);
    assert_eq!(
        expected, "0.5",
        "node --experimental-strip-types evaluates the accumulator to 0.5"
    );
    let stdout = run_generated_crate(
        "rd53_local",
        &rust,
        &runtime_main("    println!(\"{}\", rd53_local::got(&ctx));\n"),
    );
    assert_eq!(
        stdout.trim(),
        "0",
        "the declared `i64` narrows 0.5 to 0; the compiler must not widen an explicitly annotated \
         local to fake node's 0.5"
    );
}

const WIDTHS_SOURCE: &str = "
function shrink(x: i8): i8 { x = x + 0.5; return x; }
function widen(x: i32): i32 { x = x + 0.5; return x; }
export function got(): number { return shrink(3) + widen(4); }
";

#[test]
fn annotated_narrow_integer_parameters_keep_their_declared_widths() {
    let rust = rust_of(WIDTHS_SOURCE);
    let flat = normalized(&rust);
    for signature in [
        "fnshrink<'a>(__ctx:&ts_aot_runtime::Ctx<'a>,mutx:i8)->i8",
        "fnwiden<'a>(__ctx:&ts_aot_runtime::Ctx<'a>,mutx:i32)->i32",
    ] {
        assert!(
            flat.contains(signature),
            "an explicitly annotated parameter must keep its declared width; expected \
             {signature:?}; got:\n{rust}"
        );
    }
    let expected = node_stdout("widths", WIDTHS_SOURCE, &["got()"]);
    assert_eq!(
        expected, "8",
        "node --experimental-strip-types evaluates `shrink(3) + widen(4)` to 8"
    );
    let stdout = run_generated_crate(
        "rd53_widths",
        &rust,
        &runtime_main("    println!(\"{}\", rd53_widths::got(&ctx));\n"),
    );
    assert_eq!(
        stdout.trim(),
        "7",
        "`i8` and `i32` narrow 3.5 and 4.5 to 3 and 4, so the dialect sum is 7"
    );
}

const FIELDS_SOURCE: &str = "
class Ann { s: i64 = 0; add(): number { this.s = this.s + 0.25; return this.s; } }
class Inf { s = 0; add(): number { this.s = this.s + 0.25; return this.s; } }
export function gotAnn(): number { const a = new Ann(); a.add(); return a.add(); }
export function gotInf(): number { const b = new Inf(); b.add(); return b.add(); }
";

#[test]
fn an_annotated_field_keeps_its_declared_type_while_an_inferred_field_widens() {
    let rust = rust_of(FIELDS_SOURCE);
    let flat = normalized(&rust);
    assert!(
        flat.contains("pubstructAnn{pubs:::std::rc::Rc<::core::cell::RefCell<i64>>"),
        "`s: i64` must keep the declared field type; got:\n{rust}"
    );
    assert!(
        flat.contains("pubstructInf{pubs:::std::rc::Rc<::core::cell::RefCell<f64>>"),
        "the inferred field `s = 0` must still widen to `f64`, so the fix must not drop the \
         widening feature; got:\n{rust}"
    );
    let expected = node_stdout("fields", FIELDS_SOURCE, &["gotAnn()", "gotInf()"]);
    assert_eq!(
        expected, "0.5\n0.5",
        "node --experimental-strip-types evaluates both accumulators to 0.5"
    );
    let stdout = run_generated_crate(
        "rd53_fields",
        &rust,
        &runtime_main(
            "    println!(\"{}\", rd53_fields::gotAnn(&ctx));\n    \
             println!(\"{}\", rd53_fields::gotInf(&ctx));\n",
        ),
    );
    assert_eq!(
        stdout.trim(),
        "0\n0.5",
        "the declared `i64` field stays 0 while the inferred field follows node to 0.5"
    );
}

const BYTE_FIELD_SOURCE: &str = "
class Byte { n: u8 = 0; add(): number { this.n = this.n + 0.5; return this.n; } }
export function got(): number { const b = new Byte(); b.add(); return b.add(); }
";

#[test]
fn an_annotated_u8_field_keeps_the_declared_width() {
    let rust = rust_of(BYTE_FIELD_SOURCE);
    let flat = normalized(&rust);
    assert!(
        flat.contains("pubstructByte{pubn:::std::rc::Rc<::core::cell::RefCell<u8>>"),
        "a declared `u8` field must keep its width; got:\n{rust}"
    );
    let expected = node_stdout("byte", BYTE_FIELD_SOURCE, &["got()"]);
    assert_eq!(
        expected, "1",
        "node --experimental-strip-types evaluates the `u8` accumulator to 1"
    );
    let stdout = run_generated_crate(
        "rd53_byte",
        &rust,
        &runtime_main("    println!(\"{}\", rd53_byte::got(&ctx));\n"),
    );
    assert_eq!(
        stdout.trim(),
        "0",
        "each `(n + 0.5) as u8` narrows to 0, so the declared `u8` field stays 0"
    );
}

const ANNOTATED_ELEMENT_SOURCE: &str = "
export function got(): i64 { const xs: i64[] = [0]; xs[0] = xs[0] + 0.5; return xs[0]; }
";

#[test]
fn an_annotated_array_element_keeps_the_declared_element_type() {
    let rust = rust_of(ANNOTATED_ELEMENT_SOURCE);
    let flat = normalized(&rust);
    assert!(
        flat.contains("Array<'a,i64>"),
        "the declared `i64[]` must keep its `i64` element type; got:\n{rust}"
    );
    assert!(
        flat.contains("__ts_aot_array_integer_element::<i64>"),
        "the float write into the declared `i64` element keeps the existing dialect narrowing; \
         got:\n{rust}"
    );
    let expected = node_stdout("element", ANNOTATED_ELEMENT_SOURCE, &["got()"]);
    assert_eq!(
        expected, "0.5",
        "node --experimental-strip-types evaluates the element write to 0.5"
    );
    let output = run_generated_crate_output(
        "rd53_element",
        &rust,
        &runtime_main("    println!(\"{}\", rd53_element::got(&ctx));\n"),
    );
    assert!(
        !output.status.success(),
        "writing 0.5 into a declared `i64` element must be a checked conversion rather than a \
         silent truncation; stdout:\n{}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("cannot be stored in an integer type"),
        "the element write must report the unrepresentable value; stderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
