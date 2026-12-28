use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};
use ts_aot_test_support::run_generated_crate;

fn compile(source: &str) -> DriverOutput {
    Driver::new().compile_source(
        "test.ts",
        source,
        &CompileOptions {
            emit: EmitStage::Rust,
            module: true,
        },
    )
}

fn refused(source: &str) -> String {
    let out = compile(source);
    let codes: Vec<&str> = out
        .diagnostics
        .errors()
        .map(|diagnostic| diagnostic.code.as_str())
        .collect();
    assert!(
        codes.contains(&"E0515"),
        "a generator body that captures a borrowed value must be refused with E0515; got {codes:?} \
         with diagnostics {:?}",
        out.diagnostics
    );
    assert!(
        out.rust_source.is_none(),
        "a refused generator must not emit Rust; got:\n{:?}",
        out.rust_source
    );
    out.diagnostics
        .errors()
        .find(|diagnostic| diagnostic.code.as_str() == "E0515")
        .map_or_else(String::new, |diagnostic| diagnostic.message.clone())
}

fn rust_of(source: &str) -> String {
    let out = compile(source);
    assert!(
        !out.has_errors(),
        "must compile through the full pipeline; got {:?}",
        out.diagnostics
    );
    out.rust_source
        .expect("emit-rust must populate rust_source")
}

fn main_that_prints(package: &str, rust: &str) -> String {
    let tla = if rust.contains("__ts_aot_dispatch_ts_aot_tla_main") {
        format!("{package}::__ts_aot_dispatch_ts_aot_tla_main(&ctx, &[]);")
    } else {
        String::new()
    };
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\n\
         struct NoHost;\n\
         impl Host for NoHost {{}}\n\n\
         fn main() {{\n    \
         let host = NoHost;\n    \
         let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    \
         {tla}\n    \
         println!(\"{{}}\", {package}::got(&ctx));\n}}\n"
    )
}

fn run_and_normalize(package: &str, source: &str, expected: &str) {
    let rust = rust_of(source);
    let main = main_that_prints(package, &rust);
    let stdout = run_generated_crate(package, &rust, &main);
    let printed = stdout.lines().last().unwrap_or_default().trim().to_owned();
    assert_eq!(
        printed, expected,
        "`node --experimental-strip-types` v26.13.1 prints {expected} for this source, so the \
         generated crate must print {expected}; got `{printed}` with stdout:\n{stdout}"
    );
}

const GENERATOR_THAT_CALLS: &str = "function add(a: number, b: number): number { return a + b; } \
     function* gen(): Generator<number> { yield add(1, 2); } \
     export function got(): number { const it = gen(); const a = it.next(); return a.value ?? -1; }";

const GENERATOR_THAT_ALLOCATES: &str = "function* gen(): Generator<number> { \
     const xs: number[] = [1, 2, 3]; yield xs[0]; } \
     export function got(): number { const it = gen(); const a = it.next(); return a.value ?? -1; }";

const GENERATOR_WITH_STRING_PARAMETER: &str = "function* gen(s: string): Generator<string> { yield s; } \
     export function got(): number { let n = 0; for (const v of gen(\"hi\")) { n = n + v.length; } \
     return n; }";

const GENERATOR_WITHOUT_CAPTURES: &str = "function* one(): Generator<number> { yield 1; yield 2; } \
     export function got(): number { const it = one(); const a = it.next(); const b = it.next(); \
     return (a.value ?? 0) + (b.value ?? 0); }";

const GENERATOR_METHOD_READING_THIS: &str = "class C { x: number = 1; \
     *n(): Generator<number> { yield this.x; } } \
     export function got(): number { const c = new C(); const it = c.n(); const a = it.next(); \
     return a.value ?? -1; }";

#[test]
fn a_generator_body_that_calls_a_function_is_refused() {
    let message = refused(GENERATOR_THAT_CALLS);
    assert!(
        message.contains("'static"),
        "the refusal must name the `'static` producer bound; got: {message}"
    );
}

#[test]
fn a_generator_body_that_builds_an_arena_backed_value_is_refused() {
    refused(GENERATOR_THAT_ALLOCATES);
}

#[test]
fn a_generator_body_that_reads_an_owned_string_parameter_still_compiles_and_runs() {
    run_and_normalize(
        "rd15_generator_string_parameter",
        GENERATOR_WITH_STRING_PARAMETER,
        "2",
    );
}

#[test]
fn a_generator_body_without_arena_captures_still_compiles_and_runs() {
    run_and_normalize("rd15_generator_plain", GENERATOR_WITHOUT_CAPTURES, "3");
}

#[test]
fn a_generator_method_reading_a_lifetime_free_receiver_still_compiles_and_runs() {
    run_and_normalize("rd15_generator_method", GENERATOR_METHOD_READING_THIS, "1");
}
