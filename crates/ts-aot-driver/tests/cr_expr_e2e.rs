use ts_aot_driver::{CompileOptions, Driver, EmitStage};
use ts_aot_test_support::run_generated_crate;

fn compile(source: &str) -> ts_aot_driver::DriverOutput {
    Driver::new().compile_source(
        "test.ts",
        source,
        &CompileOptions {
            emit: EmitStage::Rust,
            module: true,
        },
    )
}

fn codes(out: &ts_aot_driver::DriverOutput) -> Vec<String> {
    out.diagnostics
        .iter()
        .map(|d| d.code.as_str().to_owned())
        .collect()
}

fn module_main(package: &str, expected: f64, run_tla: bool) -> String {
    let literal = format!("{expected:?}");
    let tla = if run_tla {
        format!("    {package}::__ts_aot_dispatch_ts_aot_tla_main(&ctx, &[]);\n")
    } else {
        String::new()
    };
    format!(
        r#"
use ts_aot_runtime::{{Bump, Ctx, Host}};

struct NoHost;
impl Host for NoHost {{}}

fn main() {{
    let host = NoHost;
    let bump = Bump::new();
    let ctx = Ctx {{ arena: &bump, host: &host }};
{tla}    assert_eq!({package}::got(&ctx), {literal});
    println!("ok");
}}
"#
    )
}

fn runs_to(package: &str, source: &str, expected: f64) {
    runs_to_with_tla(package, source, expected, false);
}

fn runs_to_with_tla(package: &str, source: &str, expected: f64, run_tla: bool) {
    let out = compile(source);
    assert!(!out.has_errors(), "must compile; got {:?}", codes(&out));
    let rust = out.rust_source.expect("must emit Rust");
    let stdout = run_generated_crate(package, &rust, &module_main(package, expected, run_tla));
    assert!(stdout.contains("ok"), "got stdout:\n{stdout}");
}

fn normalized(rust: &str) -> String {
    rust.chars().filter(|c| !c.is_whitespace()).collect()
}

fn refuses_with(source: &str, code: &str, message: &str) {
    let out = compile(source);
    assert!(out.has_errors(), "must refuse; got {:?}", codes(&out));
    let diagnostic = out
        .diagnostics
        .iter()
        .find(|d| d.code.as_str() == code)
        .unwrap_or_else(|| panic!("expected {code}; got {:?}", codes(&out)));
    assert!(
        diagnostic.message.contains(message),
        "expected {code} message to contain {message:?}; got {:?}",
        diagnostic.message
    );
    assert!(
        out.rust_source.is_none(),
        "a refused source must not emit Rust; got {:?}",
        out.rust_source
    );
}

#[test]
fn a_super_member_that_is_only_a_call_argument_is_rejected() {
    const SOURCE: &str = r"
class Base {
  value(): number { return 7; }
}
class Derived extends Base {
  make(): number {
    return make(super.value)();
  }
}
function make(fn: () => number): () => number {
  return fn;
}
function got(): number {
  return new Derived().make();
}
";
    refuses_with(SOURCE, "E0500", "only supported as a direct call");
}

#[test]
fn a_direct_super_member_call_is_accepted() {
    const SOURCE: &str = r"
class Base {
  value(): number { return 7; }
}
class Derived extends Base {
  make(): number {
    return super.value();
  }
}
export function got(): number {
  return new Derived().make();
}
";
    runs_to("super_direct_call", SOURCE, 7.0);
}

#[test]
fn a_lifted_static_method_rejects_extra_arguments() {
    const SOURCE: &str = r"
function outer(): number {
  const captured = 5;
  class Holder {
    static value(): number { return captured; }
  }
  return Holder.value(1);
}
function got(): number {
  return outer();
}
";
    refuses_with(SOURCE, "E0500", "argument");
}

#[test]
fn a_lifted_static_method_accepts_its_source_arity() {
    const SOURCE: &str = r"
function outer(): number {
  const captured = 5;
  class Holder {
    static value(): number { return captured; }
  }
  return Holder.value();
}
export function got(): number {
  return outer();
}
";
    runs_to("lifted_static_arity", SOURCE, 5.0);
}

#[test]
fn a_nested_class_static_this_cannot_read_an_enclosing_private() {
    const SOURCE: &str = r"
class Outer {
  static #secret: number = 7;
  static make(): number {
    class Inner {
      static leak(): number { return this.#secret; }
    }
    return Inner.leak();
  }
}
function got(): number {
  return Outer.make();
}
";
    refuses_with(
        SOURCE,
        "E0500",
        "can only be accessed through the class that declares it",
    );
}

#[test]
fn a_declaring_class_static_this_reads_its_private() {
    const SOURCE: &str = r"
class Outer {
  static #secret: number = 7;
  static make(): number {
    return this.#secret;
  }
}
export function got(): number {
  return Outer.make();
}
";
    runs_to_with_tla("static_this_own", SOURCE, 7.0, true);
}

#[test]
fn a_generator_expression_rejects_mixed_non_numeric_yields() {
    const SOURCE: &str = r#"
function build(): number {
  const gen = function* () {
    const a: number = 1;
    const b: string = "x";
    yield a;
    yield b;
  };
  return 0;
}
function got(): number {
  return build();
}
"#;
    refuses_with(SOURCE, "E0415", "incompatible");
}

#[test]
fn a_generator_expression_promotes_mixed_numeric_yields() {
    const SOURCE: &str = r"
function build(): number {
  const gen = function* () {
    yield 1;
    yield 2.5;
  };
  return 0;
}
export function got(): number {
  return build();
}
";
    let out = compile(SOURCE);
    assert!(!out.has_errors(), "must compile; got {:?}", codes(&out));
    let rust = out.rust_source.expect("must emit Rust");
    let flat = normalized(&rust);
    assert!(
        flat.contains("Generator<f64>"),
        "mixed numeric yields must promote to f64; got:\n{rust}"
    );
    assert!(
        flat.contains("yield_((1asf64))"),
        "the integer yield must be coerced to f64; got:\n{rust}"
    );
    let stdout = run_generated_crate(
        "generator_numeric_promotion",
        &rust,
        &module_main("generator_numeric_promotion", 0.0, false),
    );
    assert!(stdout.contains("ok"), "got stdout:\n{stdout}");
}
