use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};
use ts_aot_test_support::run_generated_crate;

fn compile_module(source: &str) -> DriverOutput {
    Driver::new().compile_source(
        "test.ts",
        source,
        &CompileOptions {
            emit: EmitStage::Rust,
            module: true,
        },
    )
}

fn rust_of(source: &str) -> String {
    let out = compile_module(source);
    assert!(
        !out.has_errors(),
        "must compile through the full pipeline; got {:?}",
        out.diagnostics
    );
    out.rust_source
        .expect("emit-rust must populate rust_source")
}

fn assert_refused(source: &str, code: &str, message_part: &str) {
    let out = compile_module(source);
    let rejected = out
        .diagnostics
        .iter()
        .find(|d| d.code.as_str() == code)
        .unwrap_or_else(|| panic!("expected {code}; got {:?}", out.diagnostics));
    assert!(
        rejected.message.contains(message_part),
        "the diagnostic must contain `{message_part}`; got `{}`",
        rejected.message
    );
    assert!(
        out.rust_source.is_none(),
        "no Rust may be emitted for a refused call; got:\n{:?}",
        out.rust_source
    );
}

fn node_number(label: &str, source: &str, expression: &str) -> f64 {
    let dir = std::env::temp_dir().join(format!("ts_aot_cr_passes_{}_{label}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create the node fixture directory");
    let file = dir.join("fixture.ts");
    std::fs::write(&file, format!("{source}\nconsole.log({expression});\n"))
        .expect("write the node fixture");
    let output = std::process::Command::new("node")
        .arg("--experimental-strip-types")
        .arg(&file)
        .output()
        .expect("run node --experimental-strip-types");
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        output.status.success(),
        "node --experimental-strip-types must run the fixture;\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let printed = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    printed.parse::<f64>().unwrap_or_else(|_| {
        panic!(
            "node --experimental-strip-types must print a number for `{expression}`; got:\n{printed}"
        )
    })
}

fn main_that_asserts(package: &str, expected: &str) -> String {
    format!(
        r#"
use ts_aot_runtime::{{Bump, Ctx, Host}};

struct NoHost;
impl Host for NoHost {{}}

fn main() {{
    let host = NoHost;
    let bump = Bump::new();
    let ctx = Ctx {{ arena: &bump, host: &host }};
    assert_eq!({package}::got(&ctx), {expected});
    println!("ok");
}}
"#
    )
}

fn runs_to(package: &str, source: &str, expected: &str) {
    let rust = rust_of(source);
    let stdout = run_generated_crate(package, &rust, &main_that_asserts(package, expected));
    assert!(stdout.contains("ok"), "got stdout:\n{stdout}");
}

#[test]
fn an_owned_global_array_read_keeps_the_receiver_selected_before_the_index() {
    const SOURCE: &str = "class C { x: number; constructor(x: number) { this.x = x; } } \
         let a: (C | undefined)[] = []; \
         let b: (C | undefined)[] = []; \
         function swap(): number { a = b; return 0; } \
         export function got(): number { \
         const arr1: (C | undefined)[] = [new C(1)]; \
         const arr2: (C | undefined)[] = [new C(9)]; \
         a = arr1; b = arr2; \
         const v = a[swap()]; const w = v?.x; return w === 9 ? 2 : 1; }";
    runs_to("cr_owned_global_index", SOURCE, "1.0");
}

#[test]
fn an_absent_optional_callee_still_evaluates_its_arguments() {
    const SOURCE: &str = "let log: number = 0; \
         function bump(): number { log = log + 1; return 0; } \
         export function got(): number { \
         const f: ((x: number) => number) | undefined = undefined; \
         f(bump()); return log; } \
         export function read_log(): number { return log; }";
    let rust = rust_of(SOURCE);
    let main = r#"
use ts_aot_runtime::{Bump, Ctx, Host};

struct NoHost;
impl Host for NoHost {}

fn main() {
    let host = NoHost;
    let bump = Bump::new();
    let ctx = Ctx { arena: &bump, host: &host };
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        cr_absent_callee_args::got(&ctx);
    }));
    assert!(outcome.is_err(), "an absent function value must fail the call");
    assert_eq!(cr_absent_callee_args::read_log(&ctx), 1.0);
    println!("ok");
}
"#;
    let stdout = run_generated_crate("cr_absent_callee_args", &rust, main);
    assert!(stdout.contains("ok"), "got stdout:\n{stdout}");
}

#[test]
fn a_write_to_a_same_named_field_of_another_class_is_not_initialization() {
    const SOURCE: &str = "class A { f: () => number; } \
         class B { f: () => number; } \
         function init_a(a: A): void { a.f = (): number => 3; } \
         export function got(): number { const b = new B(); return b.f(); }";
    assert_refused(SOURCE, "E0421", "unset function value");
}

#[test]
fn a_field_write_after_the_call_is_not_prior_initialization() {
    const SOURCE: &str = "class A { f: () => number; } \
         export function got(): number { const a = new A(); a.f(); \
         a.f = (): number => 1; return 0; }";
    assert_refused(SOURCE, "E0421", "unset function value");
}

#[test]
fn a_field_write_before_the_call_is_still_prior_initialization() {
    const SOURCE: &str = "class A { f: () => number; } \
         export function got(): number { const a = new A(); a.f = (): number => 1; \
         return a.f(); }";
    runs_to("cr_e421_prior_write", SOURCE, "1.0");
}

#[test]
fn a_super_alias_return_retypes_the_enclosing_method() {
    const SOURCE: &str = "class A { v: number = 0; self(): A { this.v = 5; return this; } } \
         class B extends A { extra: number = 7; m(): A { return super.self(); } } \
         export function got(): number { const r: B = new B().m(); return r.extra; }";
    let expected = node_number("super_alias_return", SOURCE, "got()");
    let rust = rust_of(SOURCE);
    let norm: String = rust.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        norm.contains("fnB__m<'a>(&self,__ctx:&ts_aot_runtime::Ctx<'a>,)->B"),
        "`m` returns the receiver of `super.self()`, so the emitted signature must carry the \
         subclass type and not the declared `A`; got:\n{rust}"
    );
    let stdout = run_generated_crate(
        "cr_super_alias_return",
        &rust,
        &main_that_asserts("cr_super_alias_return", &format!("{expected:?}_f64")),
    );
    assert!(stdout.contains("ok"), "got stdout:\n{stdout}");
}

#[test]
fn a_two_layer_optional_numeric_argument_mismatch_is_refused() {
    const SOURCE: &str = "let maybe: Int32Array | undefined = undefined; \
         function inner(x?: number | undefined): number { return 0; } \
         function outer(y?: number | undefined): number { return inner(y); } \
         export function got(): number { return outer(maybe?.[0]); }";
    assert_refused(SOURCE, "E0408", "doubly optional numeric argument");
}
